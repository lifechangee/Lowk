use crate::state::{AppState, Shared};
use lowk_types::*;
use std::sync::atomic::Ordering;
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

pub fn apply(st: &AppState, phase: SessionPhase) {
    let t = std::time::Instant::now();
    let Ok(stealth) = st.stealth() else { return };
    let ov = st.settings.get().overlay;
    let (overlay, pill, forget_hidden) = plan(
        ov.visibility,
        phase,
        st.overlay_user_hidden.load(Ordering::SeqCst),
    );
    if forget_hidden {
        st.overlay_user_hidden.store(false, Ordering::SeqCst);
    }
    match overlay {
        Act::Show => {
            if let Some(p) = &stealth.pill {
                p.hide();
            }
            if let Err(e) = stealth.controller.show() {
                tracing::error!(%e, "overlay not shown (failed closed)");
            }
        }
        Act::Hide => {
            stealth.controller.hide();
            st.place_overlay();
            tracing::info!(?phase, ms = t.elapsed().as_millis() as u64, "overlay hidden");
        }
        Act::Keep => {}
    }
    sync_binds(st);
    match pill {
        Act::Hide if overlay != Act::Show => {
            if let Some(p) = &stealth.pill {
                p.hide();
            }
        }
        Act::Show => {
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
        _ => {}
    }
}

pub fn toggle(st: &AppState) -> Result<()> {
    if !toggle_allowed(st.session.state().phase) {
        tracing::debug!("toggle_overlay ignored outside a call");
        return Ok(());
    }
    let stealth = st.stealth()?;
    if stealth.guard.is_visible(lowk_stealth::OVERLAY) {
        st.overlay_user_hidden.store(true, Ordering::SeqCst);
        stealth.controller.hide();
    } else {
        st.overlay_user_hidden.store(false, Ordering::SeqCst);
        if let Some(p) = &stealth.pill {
            p.hide();
        }
        stealth.controller.show()?;
    }
    sync_binds(st);
    Ok(())
}

pub fn works_while_hidden(a: ActionId) -> bool {
    matches!(
        a,
        ActionId::ToggleOverlay | ActionId::ToggleRecord | ActionId::MarkMoment
    )
}

fn hidden_by_hand(st: &AppState) -> bool {
    st.overlay_user_hidden.load(Ordering::SeqCst) && toggle_allowed(st.session.state().phase)
}

pub fn sync_binds(st: &AppState) {
    let hidden = hidden_by_hand(st);
    if st.binds_released.swap(hidden, Ordering::SeqCst) != hidden {
        crate::boot::apply_binds(st);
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

pub fn follow_code(st: &Shared, lines: &[String]) {
    if lines.is_empty() {
        st.input.lock().watch_typing(None);
        *st.code.lock() = None;
        return;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    *st.code.lock() = Some(crate::follow_code::CodeFollower::new(lines));
    st.input.lock().watch_typing(Some(tx));
    let st = st.clone();
    let spawned = std::thread::Builder::new()
        .name("lowk-follow-code".into())
        .spawn(move || {
            for key in rx {
                let Ok(stealth) = st.stealth() else { continue };
                if !stealth.guard.is_visible(lowk_stealth::OVERLAY)
                    || stealth.controller.mode() == OverlayMode::Interactive
                {
                    continue;
                }
                let moved = st.code.lock().as_mut().and_then(|f| {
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
}
