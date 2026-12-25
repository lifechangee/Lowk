use crate::state::Shared;
use lowk_stealth::{RawWindow, AREA, MAIN, OVERLAY, PILL};
use lowk_types::*;
use raw_window_handle::HasWindowHandle;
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

fn open_main_inner(app: &AppHandle) -> Result<()> {
    if let Some(w) = app.get_webview_window(MAIN) {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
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
    let _ = w.show();
    let _ = w.set_focus();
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
                if let Ok(s) = st.stealth() {
                    s.controller.hide();
                }
                crate::visibility::sync_follow(&st);
            }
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
    if label == OVERLAY || label == MAIN || label == PILL {
        s.on_window_event(label, kind);
    }
}

#[cfg(test)]
mod tests {
    use super::clamp_to_area;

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
