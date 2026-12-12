//! stealth status, overlay control. Every window flag is set in Rust; the
//! frontend has no `core:window` permission at all.
use crate::state::{AppState, Shared};
use lowk_types::*;
use std::sync::Arc;
use tauri::{Emitter, Manager, State};

#[tauri::command(async)]
#[specta::specta]
pub fn stealth_status(st: State<'_, Shared>) -> StealthStatus {
    st.stealth()
        .map(|s| s.controller.status())
        .unwrap_or_else(|e| StealthStatus::Unavailable(e.to_string()))
}

/// Paints the overlay sentinel, grabs the screen like a normal capturer and
/// checks the sentinel is absent (needs Screen Recording on macOS).
/// The APPLIED capture visibility of the overlay and pill (a window that loads late missed the event).
#[tauri::command(async)]
#[specta::specta]
pub fn stealth_capture_applied(st: State<'_, Shared>) -> bool {
    st.stealth().map(|s| s.capture.applied()).unwrap_or(false)
}

#[tauri::command(async)]
#[specta::specta]
pub async fn stealth_selftest(st: State<'_, Shared>) -> Result<SelfTestReport> {
    let stealth = st.stealth()?.clone();
    let app = st.app.clone();
    let _ = app.emit_to(
        tauri::EventTarget::webview_window("overlay"),
        "overlay://sentinel",
        true,
    );
    tokio_sleep(450).await;
    let r = tauri::async_runtime::spawn_blocking(move || stealth.controller.selftest())
        .await
        .map_err(|e| AppError::new(ErrorCode::Unknown).with_detail(e.to_string()))?;
    let _ = app.emit_to(
        tauri::EventTarget::webview_window("overlay"),
        "overlay://sentinel",
        false,
    );
    r
}

async fn tokio_sleep(ms: u64) {
    let _ = tauri::async_runtime::spawn_blocking(move || {
        std::thread::sleep(std::time::Duration::from_millis(ms))
    })
    .await;
}

#[tauri::command(async)]
#[specta::specta]
pub fn overlay_set_mode(st: State<'_, Shared>, mode: OverlayMode) -> Result<()> {
    st.stealth()?.controller.set_mode(mode)
}

#[tauri::command(async)]
#[specta::specta]
pub fn overlay_show(st: State<'_, Shared>) -> Result<()> {
    if !crate::visibility::toggle_allowed(st.session.state().phase) {
        tracing::debug!("overlay_show ignored outside a call");
        return Ok(());
    }
    st.overlay_user_hidden
        .store(false, std::sync::atomic::Ordering::SeqCst);
    st.stealth()?.controller.show()
}

#[tauri::command(async)]
#[specta::specta]
pub fn overlay_hide(st: State<'_, Shared>) -> Result<()> {
    st.overlay_user_hidden
        .store(true, std::sync::atomic::Ordering::SeqCst);
    st.stealth()?.controller.hide();
    Ok(())
}

/// Esc in the interactive overlay: back to click-through.
#[tauri::command(async)]
#[specta::specta]
pub fn overlay_escape(st: State<'_, Shared>) -> Result<()> {
    st.stealth()?.overlay.escape();
    Ok(())
}

/// Header drag while interactive (plain pointer drag: the overlay keeps
/// receiving mouse events, unlike the hold-to-move magnet which is click-through).
#[tauri::command(async)]
#[specta::specta]
pub fn overlay_drag_start(st: State<'_, Shared>) -> Result<()> {
    let f = st.stealth()?.overlay.frame();
    *st.drag_origin.lock() = Some((f.x, f.y));
    Ok(())
}

#[tauri::command(async)]
#[specta::specta]
pub fn overlay_drag_to(st: State<'_, Shared>, dx: f64, dy: f64) -> Result<()> {
    if let Some((x, y)) = *st.drag_origin.lock() {
        st.stealth()?.overlay.set_origin(x + dx, y + dy);
    }
    Ok(())
}

#[tauri::command(async)]
#[specta::specta]
pub fn overlay_drag_end(st: State<'_, Shared>) -> Result<()> {
    if st.drag_origin.lock().take().is_some() {
        remember_position(&st);
    }
    Ok(())
}

fn overlay_window(st: &AppState) -> Result<tauri::WebviewWindow> {
    st.app
        .get_webview_window(lowk_stealth::OVERLAY)
        .ok_or_else(|| AppError::new(ErrorCode::Unknown).with_detail("overlay window missing"))
}

fn ui_err(e: tauri::Error) -> AppError {
    AppError::new(ErrorCode::Unknown).with_detail(e.to_string())
}

/// Usable size of the screen the overlay is on, in logical points (a margin is left for the menu bar / taskbar);
/// `(0, 0)` when unknown (only the absolute bounds apply then).
fn screen_logical(win: &tauri::WebviewWindow) -> (f64, f64) {
    win.current_monitor()
        .ok()
        .flatten()
        .or_else(|| win.primary_monitor().ok().flatten())
        .map(|m| {
            let sf = m.scale_factor().max(0.1);
            (
                (m.size().width as f64 / sf - 40.0).max(0.0),
                (m.size().height as f64 / sf - 80.0).max(0.0),
            )
        })
        .unwrap_or((0.0, 0.0))
}

/// Set the overlay size (logical points, clamped) and put its top-left corner back where it was: the native resize
/// anchors differently per platform. The sampler follows via the origin call.
fn apply_overlay_size(
    st: &AppState,
    win: &tauri::WebviewWindow,
    want: (f64, f64),
    origin: (f64, f64),
) -> Result<(f64, f64)> {
    let (w, h) = lowk_stealth::magnet::clamp_overlay_size(want, screen_logical(win));
    win.set_size(tauri::LogicalSize::new(w, h)).map_err(ui_err)?;
    st.stealth()?.overlay.set_origin(origin.0, origin.1);
    Ok((w, h))
}

/// Resize drag of the overlay (bottom edge = height, corner = both). Same protocol as the header drag: pointer
/// deltas in screen points since the press. The window is a non-activating, capture-excluded panel, so Rust sets the
/// size; there is no native resize border.
#[tauri::command(async)]
#[specta::specta]
pub fn overlay_resize_start(st: State<'_, Shared>) -> Result<()> {
    let win = overlay_window(&st)?;
    let sf = win.scale_factor().map_err(ui_err)?;
    let size = win.inner_size().map_err(ui_err)?;
    let f = st.stealth()?.overlay.frame();
    *st.resize_origin.lock() = Some(crate::state::ResizeStart {
        size: (size.width as f64 / sf, size.height as f64 / sf),
        origin: (f.x, f.y),
    });
    Ok(())
}

#[tauri::command(async)]
#[specta::specta]
pub fn overlay_resize_to(st: State<'_, Shared>, dw: f64, dh: f64) -> Result<()> {
    let start = *st.resize_origin.lock();
    if let Some(s) = start {
        let win = overlay_window(&st)?;
        apply_overlay_size(&st, &win, (s.size.0 + dw, s.size.1 + dh), s.origin)?;
    }
    Ok(())
}

#[tauri::command(async)]
#[specta::specta]
pub fn overlay_resize_end(st: State<'_, Shared>) -> Result<()> {
    if st.resize_origin.lock().take().is_some() {
        remember_size(&st);
        remember_position(&st);
    }
    Ok(())
}

/// Persist the overlay size (logical points) for the next start.
pub fn remember_size(st: &Arc<AppState>) {
    let Ok(win) = overlay_window(st) else { return };
    let (Ok(sf), Ok(size)) = (win.scale_factor(), win.inner_size()) else {
        return;
    };
    let (w, h) = (size.width as f64 / sf, size.height as f64 / sf);
    let _ = st.settings.patch(SettingsPatch(serde_json::json!({
        "overlay": { "size": { "w": w.round(), "h": h.round() } }
    })));
}

/// G2: header-less pointer drag of the pill window (the pill is always clickable).
#[tauri::command(async)]
#[specta::specta]
pub fn pill_drag_start(st: State<'_, Shared>) -> Result<()> {
    let f = st.stealth()?.pill.as_ref().map(|p| p.frame());
    *st.pill_drag_origin.lock() = f.map(|f| (f.x, f.y));
    Ok(())
}

#[tauri::command(async)]
#[specta::specta]
pub fn pill_drag_to(st: State<'_, Shared>, dx: f64, dy: f64) -> Result<()> {
    if let Some((x, y)) = *st.pill_drag_origin.lock() {
        if let Some(p) = &st.stealth()?.pill {
            p.set_origin(x + dx, y + dy);
        }
    }
    Ok(())
}

#[tauri::command(async)]
#[specta::specta]
pub fn pill_drag_end(st: State<'_, Shared>) -> Result<()> {
    if st.pill_drag_origin.lock().take().is_some() {
        remember_pill_position(&st);
    }
    Ok(())
}

/// Interactive-mode input row: ask the AI with the typed text.
#[tauri::command(async)]
#[specta::specta]
pub fn overlay_input_submit(st: State<'_, Shared>, text: String) -> Result<QaId> {
    let template_id = st.template.lock().clone();
    st.session.ask(AskRequest {
        template_id,
        typed_text: Some(text),
    })
}

/// Persist the overlay origin for the display it is on (`primary` in M0).
pub fn remember_position(st: &Arc<AppState>) {
    let Ok(stealth) = st.stealth() else { return };
    let f = stealth.overlay.frame();
    let display = st.settings.get().overlay.display;
    let _ = st.settings.patch(SettingsPatch(serde_json::json!({
        "overlay": { "positions": { display: { "x": f.x, "y": f.y } } }
    })));
}

/// G2: persist the pill origin for the display it is on (key = the display's visible frame).
pub fn remember_pill_position(st: &Arc<AppState>) {
    let Ok(stealth) = st.stealth() else { return };
    let Some(p) = &stealth.pill else { return };
    let f = p.frame();
    let frames = p.display_frames();
    let c = (f.x + f.w / 2.0, f.y + f.h / 2.0);
    let Some(d) = lowk_stealth::magnet::display_for(c, &frames) else {
        return;
    };
    let key = lowk_stealth::magnet::display_key(&d);
    let _ = st.settings.patch(SettingsPatch(serde_json::json!({
        "overlay": { "pill_positions": { key: { "x": f.x, "y": f.y } } }
    })));
}

impl AppState {
    /// Move the overlay to its remembered origin, else top-centre of the primary display.
    pub fn place_overlay(&self) {
        let Ok(stealth) = self.stealth() else { return };
        let ov = self.settings.get().overlay;
        let frames = stealth.overlay.display_frames();
        let Some(primary) = frames.first().copied() else {
            return;
        };
        // The remembered size (clamped to this screen again) goes first: the default position centres on its width.
        let mut width = crate::windows::OVERLAY_SIZE.0;
        if let (Some(sz), Ok(win)) = (ov.size, overlay_window(self)) {
            let (w, h) = lowk_stealth::magnet::clamp_overlay_size((sz.w, sz.h), screen_logical(&win));
            if win.set_size(tauri::LogicalSize::new(w, h)).is_ok() {
                width = w;
            }
        }
        let (x, y) = match ov.positions.get(&ov.display) {
            Some(p)
                if frames
                    .iter()
                    .any(|d| p.x >= d.x && p.x < d.x + d.w && p.y >= d.y && p.y < d.y + d.h) =>
            {
                (p.x, p.y)
            }
            _ => (primary.x + (primary.w - width) / 2.0, primary.y + 48.0),
        };
        stealth.overlay.set_origin(x, y);
    }
}

/// Current adaptive tone (a window that loads late missed the events).
#[tauri::command(async)]
#[specta::specta]
pub fn overlay_tone(st: State<'_, Shared>) -> Result<Tone> {
    Ok(st.stealth()?.current_tone())
}
