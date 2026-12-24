use crate::follow_code::Seen;
use crate::state::{AppState, Shared};
use lowk_stealth::{PillCtl, StealthGuard};
use lowk_types::*;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use tauri::Manager;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Keep,
    Show,
    Hide,
}

pub fn plan(vis: OverlayVisibility, phase: SessionPhase, user_hidden: bool) -> (Act, Act, bool) {
    let active = !matches!(phase, SessionPhase::Idle | SessionPhase::Stopping);
    match (vis, active) {
        (OverlayVisibility::Manual, true) => (Act::Keep, Act::Hide, false),
        (OverlayVisibility::Manual, false) => (Act::Hide, Act::Hide, true),
        (_, true) => (if user_hidden { Act::Keep } else { Act::Show }, Act::Hide, false),
        (OverlayVisibility::RecordingOnly, false) => (Act::Hide, Act::Hide, true),
        (OverlayVisibility::Pill, false) => (Act::Hide, Act::Show, true),
    }
}

pub struct Screen<'a> {
    pub guard: &'a StealthGuard,
    pub ctl: &'a dyn OverlayController,
    pub user_hidden: &'a AtomicBool,
}

impl Screen<'_> {
    pub fn overlay(&self, act: Act) {
        match act {
            Act::Show => {
                if let Err(e) = self.ctl.show() {
                    tracing::error!(%e, "overlay not shown (failed closed)");
                }
            }
            Act::Hide => self.ctl.hide(),
            Act::Keep => {}
        }
    }

    pub fn plan(&self, vis: OverlayVisibility, phase: SessionPhase) -> (Act, Act) {
        let (overlay, pill, forget_hidden) = plan(vis, phase, self.user_hidden.load(Ordering::SeqCst));
        if forget_hidden {
            self.user_hidden.store(false, Ordering::SeqCst);
        }
        (overlay, pill)
    }

    pub fn panic_key(&self) {
        self.ctl.panic_hide();
    }

    pub fn end_panic(&self) {
        if self.guard.panic_active() {
            self.ctl.panic_hide();
        }
    }

    pub fn toggle(&self, phase: SessionPhase, pill: Option<&PillCtl>) -> Result<()> {
        if !toggle_allowed(phase) {
            tracing::debug!("toggle_overlay ignored outside a call");
            return Ok(());
        }
        if !self.guard.panic_active() && self.guard.is_visible(lowk_stealth::OVERLAY) {
            self.user_hidden.store(true, Ordering::SeqCst);
            self.ctl.hide();
        } else {
            self.end_panic();
            self.user_hidden.store(false, Ordering::SeqCst);
            if let Some(p) = pill {
                p.hide();
            }
            self.ctl.show()?;
        }
        Ok(())
    }

    pub fn released(&self, phase: SessionPhase) -> Option<Released> {
        let panic = self.guard.panic_active();
        ((panic || self.user_hidden.load(Ordering::SeqCst)) && toggle_allowed(phase))
            .then_some(Released { panic })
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

pub fn screen<'a>(st: &'a AppState, stealth: &'a lowk_stealth::Stealth) -> Screen<'a> {
    Screen {
        guard: &stealth.guard,
        ctl: &*stealth.controller,
        user_hidden: &st.overlay_user_hidden,
    }
}

pub fn apply(st: &AppState, phase: SessionPhase) {
    let t = std::time::Instant::now();
    let Ok(stealth) = st.stealth() else { return };
    let ov = st.settings.get().overlay;
    let screen = screen(st, stealth);
    let (overlay, pill) = screen.plan(ov.visibility, phase);
    if overlay == Act::Show {
        if let Some(p) = &stealth.pill {
            p.hide();
        }
    }
    screen.overlay(overlay);
    if overlay == Act::Hide {
        st.place_overlay();
        tracing::info!(?phase, ms = t.elapsed().as_millis() as u64, "overlay hidden");
    }
    crate::boot::apply_binds(st);
    sync_follow(st);
    match pill {
        Act::Hide if overlay != Act::Show => {
            if let Some(p) = &stealth.pill {
                p.hide();
            }
        }
        Act::Show => show_pill(st, stealth, &ov),
        _ => {}
    }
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

pub fn toggle(st: &AppState) -> Result<()> {
    let stealth = st.stealth()?;
    screen(st, stealth).toggle(st.session.state().phase, stealth.pill.as_ref())?;
    crate::boot::apply_binds(st);
    sync_follow(st);
    Ok(())
}

pub fn panic_key(st: &AppState) -> Result<()> {
    screen(st, st.stealth()?).panic_key();
    crate::boot::apply_binds(st);
    sync_follow(st);
    Ok(())
}

pub fn works_while_hidden(a: ActionId) -> bool {
    matches!(
        a,
        ActionId::ToggleOverlay | ActionId::ToggleRecord | ActionId::MarkMoment
    )
}

pub fn released(st: &AppState) -> Option<Released> {
    screen(st, st.stealth().ok()?).released(st.session.state().phase)
}

pub fn call_started(st: &AppState) {
    if let Ok(stealth) = st.stealth() {
        screen(st, stealth).end_panic();
    }
}

pub fn show_to_others(st: &AppState, on: bool, source: &str) -> Result<()> {
    st.stealth()?.capture.change(on, source, &|v| {
        st.settings
            .patch(SettingsPatch(
                serde_json::json!({ "stealth": { "overlay_capture_visible": v } }),
            ))
            .map(|_| ())
    })
}

pub fn follow_code(st: &AppState, lines: &[String]) {
    st.code
        .lock()
        .answer(lines, toggle_allowed(st.session.state().phase));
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
            call: toggle_allowed(st.session.state().phase),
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
                let moved = st.code.lock().follower().and_then(|f| {
                    let was = f.line();
                    let now = f.feed(key);
                    (now != was).then_some(now)
                });
                if let Some(line) = moved {
                    st.emitter
                        .broadcast(lowk_types::events::OVERLAY_CODE_LINE, serde_json::json!(line));
                }
            }
        });
    if let Err(e) = spawned {
        tracing::warn!(%e, "typed code is not followed");
    }
}

pub(crate) fn toggle_allowed(phase: SessionPhase) -> bool {
    !matches!(phase, SessionPhase::Idle | SessionPhase::Stopping)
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
    use lowk_stealth::{OverlayCtl, WindowPolicy, OVERLAY};
    use lowk_types::fakes::InlineMainThread;
    use std::sync::Arc;
    use OverlayVisibility as V;
    use SessionPhase as P;

    #[test]
    fn toggle_overlay_is_ignored_when_idle() {
        assert!(!toggle_allowed(P::Idle));
        assert!(!toggle_allowed(P::Stopping));
        assert!(toggle_allowed(P::Starting));
        assert!(toggle_allowed(P::Recording));
        assert!(toggle_allowed(P::Paused));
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
    fn the_overlay_hides_when_the_call_starts_stopping_not_when_finalization_ends() {
        for vis in [V::RecordingOnly, V::Pill] {
            let (ov, _, forget) = plan(vis, P::Stopping, false);
            assert_eq!(ov, Act::Hide, "{vis:?}: still on screen while Stopping");
            assert!(forget);
            assert_eq!(plan(vis, P::Idle, false).0, Act::Hide);
        }
    }

    #[test]
    fn idle_never_keeps_or_shows_the_overlay() {
        for vis in [V::RecordingOnly, V::Pill, V::Manual] {
            assert_eq!(plan(vis, P::Idle, false).0, Act::Hide, "{vis:?}");
            assert_eq!(plan(vis, P::Idle, true).0, Act::Hide, "{vis:?}");
        }
    }

    #[test]
    fn stopping_and_idle_agree_for_every_setting() {
        for vis in [V::RecordingOnly, V::Pill, V::Manual] {
            for hidden in [false, true] {
                assert_eq!(
                    plan(vis, P::Stopping, hidden),
                    plan(vis, P::Idle, hidden),
                    "{vis:?}"
                );
            }
        }
    }

    #[test]
    fn a_running_call_shows_the_overlay_unless_hidden_by_hand() {
        for p in [P::Starting, P::Recording, P::Paused] {
            assert_eq!(plan(V::RecordingOnly, p, false), (Act::Show, Act::Hide, false));
            assert_eq!(plan(V::RecordingOnly, p, true).0, Act::Keep);
        }
        assert_eq!(plan(V::Manual, P::Recording, false).0, Act::Keep);
        assert_eq!(plan(V::Pill, P::Idle, false), (Act::Hide, Act::Show, true));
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
        let main: Arc<dyn MainThread> = Arc::new(InlineMainThread);
        let guard = StealthGuard::new(main.clone());
        let window = Arc::new(FakeBackend::new());
        guard
            .protect_backend(OVERLAY, WindowPolicy::overlay(false), window.clone())
            .unwrap();
        let ctl = OverlayCtl::new(guard.clone(), main, window);
        let user_hidden = AtomicBool::new(false);
        let screen = Screen {
            guard: &guard,
            ctl: &*ctl,
            user_hidden: &user_hidden,
        };
        let mut phase = P::Idle;
        let live = |phase| -> Vec<ActionId> {
            let released = screen.released(phase);
            actions()
                .into_iter()
                .filter(|a| released.is_none_or(|r| r.keeps(*a)))
                .collect()
        };
        screen.overlay(screen.plan(vis, phase).0);
        for op in ops {
            match op {
                Op::Start => {
                    phase = P::Recording;
                    screen.end_panic();
                    screen.overlay(screen.plan(vis, phase).0);
                }
                Op::Stop => {
                    phase = P::Idle;
                    screen.overlay(screen.plan(vis, phase).0);
                }
                Op::Panic if live(phase).contains(&ActionId::PanicHide) => screen.panic_key(),
                Op::Toggle if live(phase).contains(&ActionId::ToggleOverlay) => {
                    screen.toggle(phase, None).unwrap()
                }
                Op::Panic | Op::Toggle => {}
            }
        }
        (guard.is_visible(OVERLAY), live(phase))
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
}
