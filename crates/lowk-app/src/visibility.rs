use crate::follow_code::Seen;
use crate::state::{AppState, Shared};
use lowk_stealth::{CaptureSwitch, StealthGuard, StuckCtl};
use lowk_types::*;
use parking_lot::Mutex;
use std::sync::mpsc::Receiver;
use tauri::Manager;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Base {
    Shown,
    #[default]
    NotAsked,
    Hand,
}

#[derive(Clone, Copy, Debug)]
pub struct Want {
    phase: SessionPhase,
    setting: OverlayVisibility,
    base: Base,
    panic: bool,
    panic_before_start: bool,
    stuck: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OnScreen {
    pub overlay: bool,
    pub pill: bool,
    pub stuck: bool,
}

pub(crate) fn live(phase: SessionPhase) -> bool {
    !matches!(phase, SessionPhase::Idle | SessionPhase::Stopping)
}

fn ran(phase: SessionPhase) -> bool {
    matches!(phase, SessionPhase::Recording | SessionPhase::Paused)
}

pub fn desired(w: Want) -> OnScreen {
    let shown = match w.base {
        Base::Shown => true,
        Base::NotAsked => w.setting != OverlayVisibility::Manual,
        Base::Hand => false,
    };
    let call = live(w.phase);
    OnScreen {
        overlay: call && !w.panic && shown,
        pill: !call && !w.panic && w.setting == OverlayVisibility::Pill,
        stuck: !w.panic && w.stuck,
    }
}

impl Want {
    pub fn new(setting: OverlayVisibility) -> Self {
        Self {
            phase: SessionPhase::Idle,
            setting,
            base: Base::NotAsked,
            panic: false,
            panic_before_start: false,
            stuck: false,
        }
    }

    pub fn phase(&mut self, next: SessionPhase) {
        let was = self.phase;
        self.phase = next;
        if was == SessionPhase::Idle && live(next) {
            self.panic_before_start = self.panic;
        }
        if (ran(next) && self.panic_before_start) || (ran(was) && !live(next)) {
            self.panic = false;
            self.panic_before_start = false;
        }
        if !live(next) {
            self.base = Base::NotAsked;
            self.panic_before_start = false;
        }
    }

    pub fn setting(&mut self, next: OverlayVisibility) {
        if self.base == Base::NotAsked && desired(*self).overlay && next == OverlayVisibility::Manual {
            self.base = Base::Shown;
        }
        self.setting = next;
    }

    pub fn toggle(&mut self) {
        if !live(self.phase) {
            tracing::debug!("toggle_overlay ignored outside a call");
        } else if desired(*self).overlay {
            self.base = Base::Hand;
        } else {
            self.base = Base::Shown;
            self.panic = false;
            self.panic_before_start = false;
        }
    }

    pub fn panic_key(&mut self) {
        self.panic = !self.panic;
        self.panic_before_start = false;
    }

    pub fn close(&mut self) {
        if live(self.phase) {
            self.base = Base::Hand;
        }
    }

    pub fn released(&self) -> Option<Released> {
        (live(self.phase) && (self.panic || self.base == Base::Hand))
            .then_some(Released { panic: self.panic })
    }
}

pub struct Ports<'a> {
    pub guard: &'a StealthGuard,
    pub ctl: &'a dyn OverlayController,
    pub show_pill: &'a dyn Fn(),
    pub hide_pill: &'a dyn Fn(),
    pub show_stuck: &'a dyn Fn(),
    pub hide_stuck: &'a dyn Fn(),
}

pub fn put(want: Want, ports: &Ports) {
    let on = desired(want);
    if !on.overlay {
        ports.ctl.hide();
    }
    if !on.pill {
        (ports.hide_pill)();
    }
    if !on.stuck {
        (ports.hide_stuck)();
    }
    ports.guard.set_panic(want.panic);
    if on.overlay {
        if let Err(e) = ports.ctl.show() {
            tracing::error!(%e, "overlay not shown (failed closed)");
        }
    }
    if on.pill {
        (ports.show_pill)();
    }
    if on.stuck {
        (ports.show_stuck)();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Released {
    pub panic: bool,
}

impl Released {
    pub fn keeps(self, a: ActionId) -> bool {
        works_while_hidden(a) || (self.panic && a == ActionId::PanicHide)
    }
}

pub fn show_stuck(window: Option<&StuckCtl>) -> bool {
    window.is_some_and(|w| {
        w.show()
            .inspect_err(|e| tracing::error!(%e, "stuck Stop window not shown (failed closed)"))
            .is_ok()
    })
}

pub fn hide_stuck(window: Option<&StuckCtl>) {
    if let Some(w) = window {
        w.hide();
    }
}

fn reconcile(st: &Shared) {
    let Ok(stealth) = st.stealth() else { return };
    let t = std::time::Instant::now();
    let mut want = *st.want.lock();
    want.stuck = crate::stuck_ui::wanted(live(want.phase));
    let ov = st.settings.get().overlay;
    put(
        want,
        &Ports {
            guard: &stealth.guard,
            ctl: &*stealth.controller,
            show_pill: &|| show_pill(st, stealth, &ov),
            hide_pill: &|| {
                if let Some(p) = &stealth.pill {
                    p.hide();
                }
            },
            show_stuck: &|| crate::stuck_ui::shown(st, show_stuck(stealth.stuck.as_ref())),
            hide_stuck: &|| {
                hide_stuck(stealth.stuck.as_ref());
                crate::stuck_ui::hidden();
            },
        },
    );
    if !live(want.phase) {
        st.place_overlay();
        tracing::info!(phase = ?want.phase, ms = t.elapsed().as_millis() as u64, "overlay hidden");
    }
}

pub fn settle(st: &AppState) {
    crate::commands::stealth::on_main(st, |st| {
        reconcile(st);
        let st2 = st.clone();
        st.driver.run(move || {
            crate::boot::apply_binds(&st2);
            reconcile_follow(&st2);
        });
    });
}
pub fn show_pill(st: &AppState, stealth: &lowk_stealth::Stealth, ov: &OverlaySettings) {
    if let Some(p) = &stealth.pill {
        if let Some(w) = st.app.get_webview_window(lowk_stealth::PILL) {
            let (pw, ph) = crate::windows::pill_size(ov.pill_edge);
            let _ = w.set_size(tauri::LogicalSize::new(pw, ph));
        }
        let saved = ov.pill_positions.clone();
        let lookup = move |d: &Rect| {
            saved
                .get(&lowk_stealth::magnet::display_key(d))
                .map(|p| (p.x, p.y))
        };
        if let Err(e) = p.show_with(ov.pill_edge, lookup) {
            tracing::error!(%e, "pill not shown (failed closed)");
        }
    }
}

pub struct Boundary<'a> {
    pub want: &'a Mutex<Want>,
    pub shared: &'a dyn Fn() -> bool,
    pub stop_sharing: &'a dyn Fn(&'static str),
    pub settle: &'a dyn Fn(),
    pub check_main: &'a dyn Fn(),
}

pub fn enter_phase(next: SessionPhase, ports: &Boundary) {
    let was = ports.want.lock().phase;
    if call_boundary(was, next) && (ports.shared)() {
        (ports.stop_sharing)(if live(next) { "call started" } else { "call ended" });
    }
    ports.want.lock().phase(next);
    (ports.settle)();
    if was == SessionPhase::Idle && next != SessionPhase::Idle {
        (ports.check_main)();
    }
}

pub fn phase(st: &AppState, phase: SessionPhase) {
    enter_phase(
        phase,
        &Boundary {
            want: &st.want,
            shared: &|| {
                st.settings.get().stealth.overlay_capture_visible
                    || st.stealth().is_ok_and(|s| s.capture.applied())
            },
            stop_sharing: &|source| {
                if let Err(e) = show_to_others(st, false, source) {
                    tracing::warn!(%e, "overlay is still visible to others after the call");
                }
            },
            settle: &|| settle(st),
            check_main: &|| {
                crate::commands::stealth::on_main(st, |st| {
                    crate::windows::enforce_main(st);
                });
            },
        },
    );
}

pub fn setting(st: &AppState, visibility: OverlayVisibility) {
    st.want.lock().setting(visibility);
    settle(st);
}

pub fn toggle(st: &AppState) -> Result<()> {
    st.stealth()?;
    st.want.lock().toggle();
    settle(st);
    Ok(())
}

pub fn panic_key(st: &Shared) -> Result<()> {
    st.stealth()?;
    st.want.lock().panic_key();
    settle(st);
    let theirs = st.clone();
    st.driver.run(move || crate::area::cancel(&theirs));
    Ok(())
}

pub fn close(st: &AppState) {
    st.want.lock().close();
    settle(st);
}

pub fn works_while_hidden(a: ActionId) -> bool {
    matches!(
        a,
        ActionId::ToggleOverlay | ActionId::ToggleRecord | ActionId::MarkMoment
    )
}

pub fn released(st: &AppState) -> Option<Released> {
    st.stealth().ok()?;
    st.want.lock().released()
}

pub fn show_to_others(st: &AppState, on: bool, source: &str) -> Result<()> {
    share(
        &st.stealth()?.capture,
        on,
        &|| st.session.state().phase,
        source,
        &|v| {
            st.settings
                .patch(SettingsPatch(
                    serde_json::json!({ "stealth": { "overlay_capture_visible": v } }),
                ))
                .map(|_| ())
        },
    )
}

fn share(
    capture: &CaptureSwitch,
    on: bool,
    phase: &dyn Fn() -> SessionPhase,
    source: &str,
    persist: &dyn Fn(bool) -> Result<()>,
) -> Result<()> {
    capture.change(on, &|| live(phase()), source, persist)
}

fn call_boundary(was: SessionPhase, next: SessionPhase) -> bool {
    live(was) != live(next)
}

pub fn follow_code(st: &AppState, lines: &[String]) {
    st.code.lock().answer(lines, live(st.session.state().phase));
    sync_follow(st);
}

pub fn sync_follow(st: &AppState) {
    let app = st.app.clone();
    st.driver.run(move || reconcile_follow(&app.state::<Shared>()));
}

fn reconcile_follow(st: &Shared) {
    let seen = st.stealth().map_or_else(
        |_| Seen::default(),
        |s| Seen {
            call: live(st.session.state().phase),
            visible: s.guard.is_visible(lowk_stealth::OVERLAY),
            interactive: s.controller.mode() == OverlayMode::Interactive,
            own_window: st
                .app
                .get_webview_window(lowk_stealth::MAIN)
                .is_some_and(|w| w.is_focused().unwrap_or(false)),
        },
    );
    let changed = st
        .code
        .lock()
        .reconcile(seen, |tx| st.input.lock().watch_typing(tx));
    match changed {
        Ok(Some(keys)) => read_keys(st.clone(), keys),
        Ok(None) => {}
        Err(e) => {
            tracing::warn!(?e, "typed code is not followed");
            st.emitter
                .broadcast(lowk_types::events::OVERLAY_CODE_LINE, serde_json::Value::Null);
        }
    }
}

fn read_keys(st: Shared, keys: Receiver<lowk_input::Typed>) {
    let spawned = std::thread::Builder::new()
        .name("lowk-follow-code".into())
        .spawn(move || {
            for key in keys {
                let told = st.code.lock().hear(key, |tx| st.input.lock().watch_typing(tx));
                if let Some(line) = told {
                    st.emitter
                        .broadcast(lowk_types::events::OVERLAY_CODE_LINE, serde_json::json!(line));
                }
            }
        });
    if let Err(e) = spawned {
        tracing::warn!(%e, "typed code is not followed");
    }
}

pub fn session_ended(st: &AppState) {
    st.emitter.broadcast(
        lowk_types::events::SESSION_ENDED,
        serde_json::json!({ "route": "home" }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use lowk_stealth::backend::fake::FakeBackend;
    use lowk_stealth::{OverlayCtl, WindowPolicy, OVERLAY, PILL, STUCK};
    use lowk_types::fakes::InlineMainThread;
    use std::sync::Arc;
    use OverlayVisibility as V;
    use SessionPhase as P;

    #[test]
    fn a_call_is_the_phases_from_start_until_stopping() {
        for p in [P::Idle, P::Stopping] {
            assert!(!live(p));
        }
        for p in [P::Starting, P::Recording, P::Paused] {
            assert!(live(p));
        }
    }

    #[test]
    fn a_hidden_overlay_keeps_only_three_hotkeys() {
        let kept: Vec<ActionId> = default_binds(Os::Macos)
            .into_iter()
            .map(|b| b.action)
            .filter(|a| works_while_hidden(*a))
            .collect();
        assert_eq!(
            kept,
            [
                ActionId::ToggleOverlay,
                ActionId::ToggleRecord,
                ActionId::MarkMoment
            ]
        );
    }

    #[test]
    fn nothing_but_the_pill_setting_puts_anything_on_screen_outside_a_call() {
        for setting in [V::RecordingOnly, V::Pill, V::Manual] {
            for phase in [P::Idle, P::Stopping] {
                for base in [Base::Shown, Base::NotAsked, Base::Hand] {
                    for panic in [false, true] {
                        let w = Want {
                            phase,
                            setting,
                            base,
                            panic,
                            panic_before_start: false,
                            stuck: false,
                        };
                        assert!(!desired(w).overlay, "{w:?}");
                        assert_eq!(desired(w).pill, setting == V::Pill && !panic, "{w:?}");
                    }
                }
            }
        }
    }

    struct Rig {
        want: Want,
        guard: StealthGuard,
        ctl: Arc<OverlayCtl>,
        stuck: StuckCtl,
    }

    impl Rig {
        fn new(setting: V) -> Self {
            Self::with_stuck(setting, FakeBackend::new())
        }
        fn with_stuck(setting: V, stuck: FakeBackend) -> Self {
            let main: Arc<dyn MainThread> = Arc::new(InlineMainThread);
            let guard = StealthGuard::new(main.clone());
            let window = Arc::new(FakeBackend::new());
            guard
                .protect_backend(OVERLAY, WindowPolicy::overlay(false), window.clone())
                .unwrap();
            guard
                .protect_backend(PILL, WindowPolicy::pill(false), Arc::new(FakeBackend::new()))
                .unwrap();
            let stuck = Arc::new(stuck);
            let _ = guard.protect_backend(STUCK, WindowPolicy::STUCK, stuck.clone());
            let stuck = StuckCtl::new(guard.clone(), main.clone(), stuck);
            let ctl = OverlayCtl::new(guard.clone(), main, window);
            let rig = Rig {
                want: Want::new(setting),
                guard,
                ctl,
                stuck,
            };
            rig.put();
            rig
        }
        fn put(&self) {
            self.put_want(self.want);
        }
        fn put_want(&self, want: Want) {
            put(
                want,
                &Ports {
                    guard: &self.guard,
                    ctl: &*self.ctl,
                    show_pill: &|| self.guard.show(PILL).unwrap(),
                    hide_pill: &|| self.guard.hide(PILL),
                    show_stuck: &|| {
                        show_stuck(Some(&self.stuck));
                    },
                    hide_stuck: &|| hide_stuck(Some(&self.stuck)),
                },
            );
        }
        fn phases(&mut self, phases: &[P]) {
            for p in phases {
                self.want.phase(*p);
                self.put();
            }
        }
        fn start(&mut self) {
            self.phases(&[P::Starting, P::Recording]);
        }
        fn stop(&mut self) {
            self.phases(&[P::Stopping, P::Idle]);
        }
        fn panic_key(&mut self) {
            self.want.panic_key();
            self.put();
        }
        fn toggle(&mut self) {
            self.want.toggle();
            self.put();
        }
        fn screen(&self) -> (bool, bool) {
            (self.guard.is_visible(OVERLAY), self.guard.is_visible(PILL))
        }
        fn live_keys(&self) -> Vec<ActionId> {
            let released = self.want.released();
            actions()
                .into_iter()
                .filter(|a| released.is_none_or(|r| r.keeps(*a)))
                .collect()
        }
    }

    #[derive(Clone, Copy, Debug)]
    enum Op {
        Start,
        Stop,
        Panic,
        Toggle,
    }

    fn actions() -> Vec<ActionId> {
        let mut all: Vec<ActionId> = default_binds(Os::Macos).into_iter().map(|b| b.action).collect();
        all.push(ActionId::PanicHide);
        all
    }

    fn run(vis: V, ops: &[Op]) -> (bool, Vec<ActionId>) {
        let mut rig = Rig::new(vis);
        for op in ops {
            match op {
                Op::Start => rig.start(),
                Op::Stop => rig.stop(),
                Op::Panic if rig.live_keys().contains(&ActionId::PanicHide) => rig.panic_key(),
                Op::Toggle if rig.live_keys().contains(&ActionId::ToggleOverlay) => rig.toggle(),
                Op::Panic | Op::Toggle => {}
            }
        }
        (rig.screen().0, rig.live_keys())
    }

    #[test]
    fn every_order_of_panic_toggle_stop_and_start() {
        use Op::{Panic as X, Start as S, Stop as E, Toggle as T};
        #[derive(Clone, Copy, Debug, PartialEq)]
        enum Keys {
            All,
            Hidden,
            Panicked,
        }
        use Keys::{All, Hidden, Panicked};
        let table: &[(V, &[Op], bool, Keys)] = &[
            (V::RecordingOnly, &[S], true, All),
            (V::RecordingOnly, &[S, X], false, Panicked),
            (V::RecordingOnly, &[S, X, X], true, All),
            (V::RecordingOnly, &[S, X, X, X], false, Panicked),
            (V::RecordingOnly, &[S, T], false, Hidden),
            (V::RecordingOnly, &[S, T, T], true, All),
            (V::RecordingOnly, &[S, T, X], false, Hidden),
            (V::RecordingOnly, &[S, X, T], true, All),
            (V::RecordingOnly, &[S, X, T, T], false, Hidden),
            (V::RecordingOnly, &[S, X, T, X], false, Panicked),
            (V::RecordingOnly, &[S, X, E], false, All),
            (V::RecordingOnly, &[S, X, E, X], false, All),
            (V::RecordingOnly, &[S, X, E, T], false, All),
            (V::RecordingOnly, &[S, X, E, S], true, All),
            (V::RecordingOnly, &[S, T, E, S], true, All),
            (V::RecordingOnly, &[X, S], true, All),
            (V::RecordingOnly, &[X, X, S], true, All),
            (V::RecordingOnly, &[X, T, S], true, All),
            (V::RecordingOnly, &[S, E, X, S], true, All),
            (V::Pill, &[S, X, X], true, All),
            (V::Pill, &[S, X, E, S], true, All),
            (V::Manual, &[S], false, All),
            (V::Manual, &[S, T], true, All),
            (V::Manual, &[S, T, X, X], true, All),
            (V::Manual, &[S, X, X], false, All),
            (V::Manual, &[S, X, T], true, All),
            (V::Manual, &[X, S, T], true, All),
        ];
        let wrong: Vec<String> = table
            .iter()
            .filter_map(|&(vis, ops, visible, keys)| {
                let (is_visible, live) = run(vis, ops);
                let all = actions().len();
                let is_keys = match live.len() {
                    n if n == all => All,
                    _ if live.contains(&ActionId::PanicHide) => Panicked,
                    _ => Hidden,
                };
                ((is_visible, is_keys) != (visible, keys))
                    .then(|| format!("{vis:?} {ops:?}: visible={is_visible} keys={is_keys:?}"))
            })
            .collect();
        assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
    }

    #[test]
    fn panic_hides_the_stuck_stop_window_and_gives_it_back() {
        let mut rig = Rig::new(V::RecordingOnly);
        rig.phases(&[P::Starting, P::Recording, P::Stopping]);
        rig.want.stuck = true;
        rig.put();
        assert!(rig.guard.is_visible(STUCK));
        assert!(!rig.screen().0, "the overlay stays hidden after Stop");
        rig.panic_key();
        assert!(!rig.guard.is_visible(STUCK));
        rig.panic_key();
        assert!(rig.guard.is_visible(STUCK));
        rig.want.stuck = false;
        rig.put();
        assert!(!rig.guard.is_visible(STUCK));
    }

    #[test]
    fn a_stuck_stop_window_that_cannot_be_hidden_is_not_shown() {
        let backend = FakeBackend::new();
        backend.0.lock().refuse_flag = true;
        let mut rig = Rig::with_stuck(V::RecordingOnly, backend.clone());
        rig.want.stuck = true;
        rig.put();
        assert!(!rig.guard.is_visible(STUCK));
        assert!(!backend.0.lock().visible);
        assert!(!show_stuck(Some(&rig.stuck)));
        assert!(!show_stuck(None));
    }

    #[test]
    fn a_failed_start_keeps_panic() {
        let mut rig = Rig::new(V::Pill);
        assert_eq!(rig.screen(), (false, true));
        rig.panic_key();
        assert_eq!(rig.screen(), (false, false));
        rig.phases(&[P::Starting]);
        assert_eq!(rig.screen(), (false, false));
        rig.phases(&[P::Idle]);
        assert_eq!(rig.screen(), (false, false), "the start failed");
        rig.start();
        assert_eq!(rig.screen(), (true, false), "a call that starts ends it");
    }

    #[test]
    fn panic_pressed_while_a_call_is_starting_stays() {
        let mut rig = Rig::new(V::RecordingOnly);
        rig.phases(&[P::Starting]);
        rig.panic_key();
        rig.phases(&[P::Recording]);
        assert_eq!(rig.screen(), (false, false));
        assert!(rig.guard.panic_active());
        rig.stop();
        rig.panic_key();
        rig.phases(&[P::Starting]);
        rig.panic_key();
        rig.panic_key();
        rig.phases(&[P::Recording]);
        assert!(rig.guard.panic_active(), "asked for again during the start");
    }

    #[test]
    fn the_pill_after_panic_and_after_stop() {
        let mut rig = Rig::new(V::Pill);
        rig.panic_key();
        rig.panic_key();
        assert_eq!(rig.screen(), (false, true), "panic pressed twice outside a call");
        rig.start();
        rig.panic_key();
        rig.stop();
        assert_eq!(rig.screen(), (false, true), "panic ends with the call");
        assert!(!rig.guard.panic_active());
        rig.start();
        rig.toggle();
        assert_eq!(rig.screen(), (false, false));
        rig.stop();
        assert_eq!(rig.screen(), (false, true));
    }

    #[test]
    fn a_setting_changed_to_manual_during_a_call_keeps_the_overlay() {
        let mut rig = Rig::new(V::RecordingOnly);
        rig.start();
        rig.want.setting(V::Manual);
        rig.put();
        assert!(rig.screen().0);
        rig.stop();
        rig.start();
        assert!(!rig.screen().0);
        rig.want.setting(V::RecordingOnly);
        rig.put();
        assert!(rig.screen().0);
    }

    #[test]
    fn a_closed_window_is_a_hand_hide_until_the_call_ends() {
        let mut rig = Rig::new(V::RecordingOnly);
        rig.start();
        rig.want.close();
        rig.put();
        rig.phases(&[P::Paused]);
        assert!(!rig.screen().0);
        assert!(rig.want.released().is_some());
        rig.stop();
        rig.start();
        assert!(rig.screen().0);
    }

    #[test]
    fn others_can_be_shown_the_overlay_only_during_a_call() {
        let rig = Rig::new(V::Pill);
        let capture = CaptureSwitch::new(rig.guard.clone(), true);
        let saved = std::cell::Cell::new(false);
        let ask = |phase| {
            share(&capture, true, &|| phase, "bind", &|v| {
                saved.set(v);
                Ok(())
            })
            .unwrap();
            (capture.applied(), saved.get())
        };
        for p in [P::Idle, P::Stopping] {
            assert_eq!(ask(p), (false, false), "{p:?}");
        }
        for p in [P::Starting, P::Recording, P::Paused] {
            assert_eq!(ask(p), (true, true), "{p:?}");
        }
    }

    #[test]
    fn sharing_ends_where_a_call_begins_and_ends() {
        assert!(call_boundary(P::Idle, P::Starting));
        assert!(call_boundary(P::Recording, P::Stopping));
        assert!(call_boundary(P::Starting, P::Idle));
        for (a, b) in [
            (P::Idle, P::Idle),
            (P::Starting, P::Recording),
            (P::Recording, P::Paused),
            (P::Stopping, P::Idle),
        ] {
            assert!(!call_boundary(a, b), "{a:?} {b:?}");
        }
    }

    #[test]
    fn a_call_starts_and_ends_hidden_from_others_and_checks_the_main_window() {
        let rig = Rig::new(V::Pill);
        let capture = CaptureSwitch::new(rig.guard.clone(), true);
        let want = Mutex::new(rig.want);
        let log = std::cell::RefCell::new(Vec::new());
        let enter = |next| {
            enter_phase(
                next,
                &Boundary {
                    want: &want,
                    shared: &|| capture.applied(),
                    stop_sharing: &|source| {
                        log.borrow_mut().push(source);
                        share(&capture, false, &|| next, source, &|_| Ok(())).unwrap();
                    },
                    settle: &|| {
                        log.borrow_mut().push("settle");
                        assert!(!capture.applied() || live(next), "shown to others outside a call");
                        rig.put_want(*want.lock());
                    },
                    check_main: &|| log.borrow_mut().push("main"),
                },
            );
            std::mem::take(&mut *log.borrow_mut())
        };
        let shown_to_others = || capture.change(true, &|| true, "bind", &|_| Ok(())).unwrap();

        shown_to_others();
        assert_eq!(enter(P::Starting), ["call started", "settle", "main"]);
        assert!(!capture.applied() && rig.screen().0);
        shown_to_others();
        assert_eq!(enter(P::Recording), ["settle"]);
        assert!(capture.applied(), "sharing lasts through the call");
        assert_eq!(enter(P::Stopping), ["call ended", "settle"]);
        assert!(!capture.applied() && rig.screen().1);
        assert_eq!(enter(P::Idle), ["settle"]);
        assert_eq!(enter(P::Starting), ["settle", "main"]);
    }

    #[test]
    fn every_change_of_the_want_reaches_the_screen() {
        let source = |f: &str| {
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("src")
                .join(f);
            let code: String = std::fs::read_to_string(path)
                .unwrap()
                .split_whitespace()
                .collect();
            code.split("#[cfg(test)]").next().unwrap().to_owned()
        };
        for (file, call) in [
            ("boot.rs", "visibility::phase(&st2,s.phase)"),
            ("boot.rs", "visibility::setting(st,new.overlay.visibility)"),
            ("boot.rs", "visibility::settle(&st2)"),
            (
                "boot.rs",
                "overlay_capture_visible&&visibility::live(st.session.state().phase)",
            ),
            (
                "actions.rs",
                "ActionId::ToggleOverlay=>crate::visibility::toggle(st)?",
            ),
            (
                "actions.rs",
                "ActionId::PanicHide=>crate::visibility::panic_key(st)?",
            ),
            ("windows.rs", "crate::visibility::close(&st)"),
            ("commands/stealth.rs", "crate::visibility::settle(self)"),
            (
                "windows.rs",
                "ifapp.try_state::<Shared>().is_none_or(|st|enforce_main(&st))",
            ),
            ("boot.rs", "windows::enforce_main(st)"),
            ("visibility.rs", "crate::windows::enforce_main(st)"),
            ("visibility.rs", "settle:&||settle(st),"),
            (
                "visibility.rs",
                "crate::boot::apply_binds(&st2);reconcile_follow(&st2);",
            ),
            ("windows.rs", "crate::area::closed_by_window(&st.driver,"),
            (
                "boot.rs",
                "new.stealth.overlay_capture_visible&&!visibility::live",
            ),
            ("boot.rs", "guard.on_unshielded("),
            ("probe.rs", "crate::visibility::panic_key(st)"),
            (
                "visibility.rs",
                "st.driver.run(move||crate::area::cancel(&theirs));",
            ),
        ] {
            assert!(source(file).contains(call), "{file} no longer calls {call}");
        }
        assert!(
            !source("probe.rs").contains("set_panic("),
            "probe.rs calls set_panic("
        );
        for file in [
            "actions.rs",
            "area.rs",
            "boot.rs",
            "windows.rs",
            "commands/stealth.rs",
            "commands/session.rs",
        ] {
            for direct in ["controller.show(", "controller.hide(", "set_panic(", "show_pill("] {
                let allowed = file == "commands/stealth.rs" && direct == "show_pill(";
                assert!(allowed || !source(file).contains(direct), "{file} calls {direct}");
            }
        }
    }
}
