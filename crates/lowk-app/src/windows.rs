use crate::state::{AppState, Shared};
use lowk_stealth::{RawWindow, AREA, MAIN, OVERLAY, PILL, STUCK};
use lowk_types::*;
use raw_window_handle::HasWindowHandle;
use std::sync::atomic::Ordering;
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder, Window, WindowEvent};

pub const OVERLAY_SIZE: (f64, f64) = (600.0, 384.0);

fn page(name: &str) -> String {
    #[cfg(debug_assertions)]
    if crate::probe::enabled() {
        return format!("{name}#probe");
    }
    name.to_string()
}

pub fn raw_window(w: &WebviewWindow) -> Result<RawWindow> {
    let h = w
        .window_handle()
        .map_err(|e| AppError::new(ErrorCode::StealthUnavailable).with_detail(e.to_string()))?;
    Ok(RawWindow::new(h.as_raw()))
}

fn err(e: tauri::Error) -> AppError {
    AppError::new(ErrorCode::Unknown).with_detail(e.to_string())
}

pub fn build_overlay(app: &AppHandle) -> Result<WebviewWindow> {
    WebviewWindowBuilder::new(app, OVERLAY, WebviewUrl::App(page("overlay.html").into()))
        .title("Lowk Overlay")
        .inner_size(OVERLAY_SIZE.0, OVERLAY_SIZE.1)
        .max_inner_size(20_000.0, 20_000.0)
        .position(120.0, 80.0)
        .visible(false)
        .decorations(false)
        .transparent(true)
        .always_on_top(true)
        .skip_taskbar(true)
        .shadow(false)
        .resizable(false)
        .focused(false)
        .visible_on_all_workspaces(true)
        .content_protected(true)
        .browser_accelerator_keys(false)
        .zoom_hotkeys_enabled(false)
        .build()
        .map_err(err)
}

pub fn build_pill(app: &AppHandle) -> Result<WebviewWindow> {
    WebviewWindowBuilder::new(app, PILL, WebviewUrl::App("overlay.html#pill".into()))
        .title("Lowk")
        .inner_size(140.0, 22.0)
        .position(0.0, 0.0)
        .visible(false)
        .decorations(false)
        .transparent(true)
        .always_on_top(true)
        .skip_taskbar(true)
        .shadow(false)
        .resizable(false)
        .focused(false)
        .accept_first_mouse(true)
        .visible_on_all_workspaces(true)
        .content_protected(true)
        .browser_accelerator_keys(false)
        .build()
        .map_err(err)
}

pub fn build_area(app: &AppHandle) -> Result<WebviewWindow> {
    WebviewWindowBuilder::new(app, AREA, WebviewUrl::App("area.html".into()))
        .title("Lowk Area")
        .inner_size(800.0, 600.0)
        .position(0.0, 0.0)
        .visible(false)
        .decorations(false)
        .transparent(true)
        .always_on_top(true)
        .skip_taskbar(true)
        .shadow(false)
        .resizable(false)
        .focused(false)
        .accept_first_mouse(true)
        .visible_on_all_workspaces(true)
        .content_protected(true)
        .browser_accelerator_keys(false)
        .build()
        .map_err(err)
}

pub fn build_stuck(app: &AppHandle) -> Result<WebviewWindow> {
    WebviewWindowBuilder::new(app, STUCK, WebviewUrl::App("stuck.html".into()))
        .title("Lowk")
        .inner_size(crate::stuck_ui::WIDTH, 160.0)
        .position(0.0, 0.0)
        .visible(false)
        .decorations(false)
        .transparent(true)
        .always_on_top(true)
        .skip_taskbar(true)
        .shadow(false)
        .resizable(false)
        .focused(false)
        .accept_first_mouse(true)
        .visible_on_all_workspaces(true)
        .content_protected(true)
        .browser_accelerator_keys(false)
        .zoom_hotkeys_enabled(false)
        .build()
        .map_err(err)
}

pub fn pill_size(edge: PillEdge) -> (f64, f64) {
    match edge {
        PillEdge::Left | PillEdge::Right => (22.0, 88.0),
        PillEdge::Top | PillEdge::Bottom => (140.0, 22.0),
    }
}

pub fn open_main(app: &AppHandle) {
    let a = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Err(e) = open_main_inner(&a) {
            tracing::error!(%e, "cannot open the main window");
        }
    });
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MainFate {
    MayShow,
    CloseForTheCall,
    LeaveVisible,
}

pub fn main_fate(hide_wanted: bool, hidden: bool, in_call: bool) -> MainFate {
    match (hide_wanted && !hidden, in_call) {
        (false, _) => MainFate::MayShow,
        (true, true) => MainFate::CloseForTheCall,
        (true, false) => MainFate::LeaveVisible,
    }
}

pub fn enforce_main(st: &AppState) -> bool {
    let Some(w) = st.app.get_webview_window(MAIN) else {
        return true;
    };
    let wanted = st.settings.get().stealth.hide_main;
    let hidden = wanted && st.stealth().is_ok_and(|s| s.guard.apply(MAIN).is_ok());
    if hidden && st.main_refused.swap(false, Ordering::SeqCst) {
        crate::tray::main_changed(&st.app);
        if let Ok(s) = st.stealth() {
            st.emitter.broadcast(
                lowk_types::events::STEALTH_STATUS,
                serde_json::json!(s.controller.status()),
            );
        }
    }
    let in_call = crate::visibility::live(st.session.state().phase);
    let fate = main_fate(wanted, hidden, in_call);
    let code = match fate {
        MainFate::MayShow => return true,
        MainFate::CloseForTheCall => {
            let _ = w.hide();
            "main_closed_unshielded"
        }
        MainFate::LeaveVisible => {
            if let Err(e) = st.settings.patch(SettingsPatch(
                serde_json::json!({ "stealth": { "hide_main": false } }),
            )) {
                tracing::error!(%e, "the switch that hides the main window could not be turned off");
            }
            "main_visible_to_others"
        }
    };
    tracing::error!(in_call, "the main window cannot be hidden from screen sharing");
    st.main_refused.store(true, Ordering::SeqCst);
    crate::tray::main_changed(&st.app);
    st.emitter.broadcast(
        lowk_types::events::APP_NOTICE,
        serde_json::json!({ "code": code }),
    );
    fate == MainFate::LeaveVisible
}

pub fn enforce_visible_main(st: &AppState) {
    let on_screen = st
        .app
        .get_webview_window(MAIN)
        .is_some_and(|w| w.is_visible().unwrap_or(true) && !w.is_minimized().unwrap_or(false));
    if on_screen {
        enforce_main(st);
    }
}

fn show_main(app: &AppHandle, w: &WebviewWindow) {
    if app.try_state::<Shared>().is_none_or(|st| enforce_main(&st)) {
        let _ = w.show();
        let _ = w.set_focus();
    }
}

fn open_main_inner(app: &AppHandle) -> Result<()> {
    if let Some(w) = app.get_webview_window(MAIN) {
        let _ = w.unminimize();
        show_main(app, &w);
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    let _ = app.set_activation_policy(tauri::ActivationPolicy::Regular);
    let w = WebviewWindowBuilder::new(app, MAIN, WebviewUrl::App(page("main.html").into()))
        .title("Lowk")
        .inner_size(1100.0, 720.0)
        .min_inner_size(800.0, 520.0)
        .visible(false)
        .build()
        .map_err(err)?;
    fit_to_work_area(&w);
    if let Some(st) = app.try_state::<Shared>() {
        if let Ok(stealth) = st.stealth() {
            let hide = st.settings.get().stealth.hide_main;
            if let Err(e) = raw_window(&w).and_then(|r| stealth.register_main(r, hide)) {
                tracing::error!(%e, "main window not registered with the stealth guard");
            }
            stealth.guard.on_policy_change();
        }
    }
    show_main(app, &w);
    Ok(())
}

type Rect = (i32, i32, u32, u32);

fn clamp_to_area(outer: Rect, area: Rect) -> Rect {
    let w = outer.2.min(area.2);
    let h = outer.3.min(area.3);
    let x = outer.0.clamp(area.0, area.0 + (area.2 - w) as i32);
    let y = outer.1.clamp(area.1, area.1 + (area.3 - h) as i32);
    (x, y, w, h)
}

fn fit_to_work_area(w: &WebviewWindow) {
    let (Ok(Some(monitor)), Ok(pos), Ok(outer), Ok(inner)) = (
        w.current_monitor(),
        w.outer_position(),
        w.outer_size(),
        w.inner_size(),
    ) else {
        return;
    };
    let a = monitor.work_area();
    let area = (a.position.x, a.position.y, a.size.width, a.size.height);
    let before = (pos.x, pos.y, outer.width, outer.height);
    let after = clamp_to_area(before, area);
    if after == before {
        return;
    }
    let chrome = (outer.width - inner.width, outer.height - inner.height);
    let _ = w.set_size(tauri::PhysicalSize::new(after.2 - chrome.0, after.3 - chrome.1));
    let _ = w.set_position(tauri::PhysicalPosition::new(after.0, after.1));
}

pub fn on_window_event(window: &Window, event: &WindowEvent) {
    let app = window.app_handle();
    let label = window.label();
    match event {
        WindowEvent::CloseRequested { api, .. } if label == OVERLAY || label == PILL => {
            api.prevent_close();
            if let Some(st) = app.try_state::<Shared>() {
                crate::visibility::close(&st);
            }
        }
        WindowEvent::CloseRequested { api, .. } if label == STUCK => {
            api.prevent_close();
            if let Some(st) = app.try_state::<Shared>() {
                crate::stuck_ui::press(&st, crate::stuck_ui::Button::Later);
            }
        }
        WindowEvent::CloseRequested { api, .. } if label == MAIN && crate::stuck_ui::holds_edit() => {
            api.prevent_close();
            let _ = window.hide();
        }
        WindowEvent::CloseRequested { api, .. } if label == AREA => {
            api.prevent_close();
            if let Some(st) = app.try_state::<Shared>() {
                let theirs = st.inner().clone();
                crate::area::closed_by_window(&st.driver, move || crate::area::cancel(&theirs));
            }
        }
        WindowEvent::CloseRequested { .. } if label == MAIN => {
            if let Some(st) = app.try_state::<Shared>() {
                if let Ok(s) = st.stealth() {
                    s.unregister_main();
                }
            }
        }
        WindowEvent::Destroyed if label == MAIN => {
            if let Some(st) = app.try_state::<Shared>() {
                crate::stuck_ui::edit(&st, None);
            }
            if let Some(st) = app.try_state::<Shared>() {
                if let Ok(s) = st.stealth() {
                    s.unregister_main();
                }
            }
            #[cfg(target_os = "macos")]
            let _ = app.set_activation_policy(tauri::ActivationPolicy::Accessory);
            if let Some(st) = app.try_state::<Shared>() {
                if let Ok(s) = st.stealth() {
                    s.guard.on_policy_change();
                }
            }
        }
        WindowEvent::ScaleFactorChanged { scale_factor, .. } if label == OVERLAY && cfg!(windows) => {
            if let Some(st) = app.try_state::<Shared>() {
                st.rescale(*scale_factor);
            }
        }
        _ => {}
    }
    if label == MAIN && matches!(event, WindowEvent::Focused(true)) {
        if let Some(st) = app.try_state::<Shared>() {
            enforce_main(&st);
        }
    }
    if label == MAIN && matches!(event, WindowEvent::Focused(_) | WindowEvent::Destroyed) {
        if let Some(st) = app.try_state::<Shared>() {
            crate::visibility::sync_follow(&st);
        }
    }
    forward_to_stealth(app, label, event);
}

fn forward_to_stealth(app: &AppHandle, label: &str, event: &WindowEvent) {
    use lowk_stealth::WindowEventKind as K;
    let kind = match event {
        WindowEvent::Focused(f) => K::Focused(*f),
        WindowEvent::Moved(_) => K::Moved,
        WindowEvent::Resized(_) => K::Resized,
        WindowEvent::ScaleFactorChanged { .. } => K::ScaleFactorChanged,
        WindowEvent::ThemeChanged(_) => K::ThemeChanged,
        _ => return,
    };
    let Some(st) = app.try_state::<Shared>() else {
        return;
    };
    let Ok(s) = st.stealth() else { return };
    if label == MAIN && !matches!(kind, K::Focused(_)) {
        return;
    }
    if label == OVERLAY || label == MAIN || label == PILL || label == STUCK {
        s.on_window_event(label, kind);
    }
}

#[cfg(test)]
mod tests {
    use super::{clamp_to_area, main_fate, MainFate};

    #[test]
    fn a_main_window_that_cannot_be_hidden_closes_in_a_call_and_is_left_visible_outside() {
        for in_call in [false, true] {
            assert_eq!(main_fate(false, false, in_call), MainFate::MayShow);
            assert_eq!(main_fate(true, true, in_call), MainFate::MayShow);
        }
        assert_eq!(main_fate(true, false, true), MainFate::CloseForTheCall);
        assert_eq!(main_fate(true, false, false), MainFate::LeaveVisible);
    }

    const AREA: (i32, i32, u32, u32) = (0, 0, 1520, 738);

    #[test]
    fn a_window_that_fits_is_left_alone() {
        assert_eq!(clamp_to_area((100, 30, 1100, 700), AREA), (100, 30, 1100, 700));
    }

    #[test]
    fn a_window_taller_than_the_work_area_is_shrunk_and_moved_up() {
        assert_eq!(clamp_to_area((200, 40, 1100, 759), AREA), (200, 0, 1100, 738));
    }

    #[test]
    fn a_window_past_the_edge_is_pulled_back_in() {
        assert_eq!(clamp_to_area((1000, 600, 1100, 720), AREA), (420, 18, 1100, 720));
    }

    #[test]
    fn a_work_area_offset_from_the_origin_is_respected() {
        assert_eq!(
            clamp_to_area((-900, 0, 800, 600), (-1920, 25, 1920, 1055)),
            (-900, 25, 800, 600)
        );
    }
}
