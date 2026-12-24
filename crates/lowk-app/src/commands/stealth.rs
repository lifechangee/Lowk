use crate::state::{AppState, Shared};
use lowk_stealth::magnet;
use lowk_types::*;
use std::io::Write;
use std::sync::Arc;
use tauri::{Emitter, Manager, State};

const FOLLOW_TRIAL: &str = "follow-trial.csv";

#[tauri::command(async)]
#[specta::specta]
pub fn stealth_status(st: State<'_, Shared>) -> StealthStatus {
    st.stealth()
        .map(|s| s.controller.status())
        .unwrap_or_else(|e| StealthStatus::Unavailable(e.to_string()))
}

#[tauri::command(async)]
#[specta::specta]
pub fn stealth_capture_applied(st: State<'_, Shared>) -> bool {
    st.stealth().map(|s| s.capture.applied()).unwrap_or(false)
}

#[tauri::command(async)]
#[specta::specta]
pub fn overlay_capture_visible(st: State<'_, Shared>, on: bool) -> Result<()> {
    crate::visibility::show_to_others(&st, on, "overlay button")
}

#[tauri::command(async)]
#[specta::specta]
pub fn overlay_follow_trial(
    st: State<'_, Shared>,
    phrase: String,
    sentences: Vec<String>,
    from: i32,
    to: i32,
) -> Result<()> {
    let Ok(mut log) = std::fs::OpenOptions::new()
        .append(true)
        .open(crate::state::data_dir()?.join(FOLLOW_TRIAL))
    else {
        return Ok(());
    };
    let t = std::time::Instant::now();
    let scores = st.svc()?.index.local_similarity(&phrase, &sentences);
    let row: Vec<String> = [
        phrase.split_whitespace().count().to_string(),
        from.to_string(),
        to.to_string(),
        t.elapsed().as_millis().to_string(),
    ]
    .into_iter()
    .chain(scores.unwrap_or_default().iter().map(|s| format!("{s:.3}")))
    .collect();
    writeln!(log, "{}", row.join(",")).map_err(|e| AppError::new(ErrorCode::Io).with_detail(e.to_string()))
}

#[tauri::command(async)]
#[specta::specta]
pub fn overlay_code_follow(st: State<'_, Shared>, lines: Vec<String>) -> Result<()> {
    crate::visibility::follow_code(st.inner(), &lines);
    Ok(())
}

#[tauri::command(async)]
#[specta::specta]
pub fn overlay_code_at(st: State<'_, Shared>, line: u32) -> Result<()> {
    if let Some(f) = st.code.lock().as_mut() {
        f.jump_to(line as usize);
        st.emitter
            .broadcast(lowk_types::events::OVERLAY_CODE_LINE, serde_json::json!(f.line()));
    }
    Ok(())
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
    st.stealth()?.controller.show()?;
    crate::visibility::sync_binds(&st);
    Ok(())
}

#[tauri::command(async)]
#[specta::specta]
pub fn overlay_hide(st: State<'_, Shared>) -> Result<()> {
    st.overlay_user_hidden
        .store(true, std::sync::atomic::Ordering::SeqCst);
    st.stealth()?.controller.hide();
    crate::visibility::sync_binds(&st);
    Ok(())
}

#[tauri::command(async)]
#[specta::specta]
pub fn overlay_escape(st: State<'_, Shared>) -> Result<()> {
    st.stealth()?.overlay.escape();
    Ok(())
}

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

fn native_scale(st: &AppState) -> f64 {
    if cfg!(windows) {
        overlay_window(st)
            .and_then(|w| {
                w.scale_factor()
                    .map_err(|e| AppError::new(ErrorCode::Unknown).with_detail(e.to_string()))
            })
            .unwrap_or(1.0)
    } else {
        1.0
    }
}

fn panel_of(frame: Rect, above: f64) -> Rect {
    Rect {
        y: frame.y + above,
        h: frame.h - above,
        ..frame
    }
}

fn layout_of(st: &AppState) -> Result<OverlayLayout> {
    let stealth = st.stealth()?;
    let place = (*st.overlay_place.lock())
        .ok_or_else(|| AppError::new(ErrorCode::Unknown).with_detail("overlay not placed yet"))?;
    let k = native_scale(st);
    let display = place.home.display(&stealth.overlay.display_frames());
    Ok(OverlayLayout {
        bottom: place.home.bottom,
        height: (place.frame.h - place.above) / k,
        above: place.above / k,
        limit: magnet::overlay_limit(display.map_or(900.0, |d| d.h / k)),
        own: st.settings.get().overlay.size.map(|s| s.h),
        fixed_window: cfg!(windows),
    })
}

fn put_overlay(
    stealth: &lowk_stealth::Stealth,
    home: &magnet::Home,
    panel: Rect,
    displays: &[Rect],
    clip: bool,
) {
    stealth
        .overlay
        .set_frame(panel, home.window(panel, displays), clip);
}

fn announce_layout(st: &AppState) {
    if let Ok(layout) = layout_of(st) {
        st.emitter
            .broadcast("overlay://layout", serde_json::json!(layout));
    }
}

#[tauri::command(async)]
#[specta::specta]
pub fn overlay_fit(st: State<'_, Shared>, height: f64, above: f64) -> Result<OverlayLayout> {
    let stealth = st.stealth()?;
    let place = *st.overlay_place.lock();
    if let (false, Some(place)) = (st.overlay_held(), place) {
        let k = native_scale(&st);
        let displays = stealth.overlay.display_frames();
        let panel = place.home.panel(
            height.max(magnet::OVERLAY_MIN.1) * k,
            magnet::OVERLAY_EDGE * k,
            &displays,
        );
        let room = place.home.display(&displays).map_or(0.0, |d| panel.y - d.y);
        let above = (above * k).max(0.0).min(room.max(0.0)).round();
        let frame = Rect {
            y: panel.y - above,
            h: panel.h + above,
            ..panel
        };
        put_overlay(stealth, &place.home, frame, &displays, true);
        *st.overlay_place.lock() = Some(crate::state::OverlayPlace {
            frame,
            above,
            ..place
        });
    }
    layout_of(&st)
}

#[tauri::command(async)]
#[specta::specta]
pub fn overlay_resize_start(st: State<'_, Shared>) -> Result<()> {
    let above = st.overlay_place.lock().map_or(0.0, |p| p.above);
    let panel = panel_of(st.stealth()?.overlay.frame(), above);
    *st.resize_origin.lock() = Some(panel);
    Ok(())
}

#[tauri::command(async)]
#[specta::specta]
pub fn overlay_resize_to(st: State<'_, Shared>, dw: f64, dh: f64) -> Result<OverlayLayout> {
    let start = *st.resize_origin.lock();
    let place = *st.overlay_place.lock();
    if let (Some(s), Some(place)) = (start, place) {
        let stealth = st.stealth()?;
        let k = native_scale(&st);
        let displays = stealth.overlay.display_frames();
        let edge = magnet::OVERLAY_EDGE * k;
        let bottom = place.home.bottom;
        let room = place.home.display(&displays).map_or((0.0, 0.0), |d| {
            let tall = if bottom {
                s.y + s.h - d.y - edge
            } else {
                d.y + d.h - edge - s.y
            };
            ((d.x + d.w - edge - s.x) / k, tall / k)
        });
        let dh = if bottom { -dh } else { dh };
        let (w, h) = magnet::clamp_overlay_size((s.w / k + dw, s.h / k + dh), room);
        let (w, h) = ((w * k).round(), (h * k).round());
        let frame = Rect {
            x: s.x,
            y: if bottom { s.y + s.h - h } else { s.y },
            w,
            h,
        };
        let home = magnet::Home {
            rect: frame,
            bottom,
            screen: place.home.display(&displays),
        };
        put_overlay(stealth, &home, frame, &displays, false);
        *st.overlay_place.lock() = Some(crate::state::OverlayPlace {
            home,
            frame,
            above: 0.0,
        });
    }
    layout_of(&st)
}

#[tauri::command(async)]
#[specta::specta]
pub fn overlay_resize_end(st: State<'_, Shared>) -> Result<()> {
    let Some(start) = st.resize_origin.lock().take() else {
        return Ok(());
    };
    let place = *st.overlay_place.lock();
    if let Some(place) = &place {
        let stealth = st.stealth()?;
        put_overlay(
            stealth,
            &place.home,
            place.frame,
            &stealth.overlay.display_frames(),
            true,
        );
    }
    if let Some(place) = place.filter(|p| p.frame != start) {
        let k = native_scale(&st);
        let r = place.home.rect;
        save_place(
            &st,
            place.home,
            serde_json::json!({ "size": { "w": (r.w / k).round(), "h": (r.h / k).round() } }),
        );
    }
    announce_layout(&st);
    Ok(())
}

#[tauri::command(async)]
#[specta::specta]
pub fn overlay_layout(st: State<'_, Shared>) -> Result<OverlayLayout> {
    layout_of(&st)
}

#[tauri::command(async)]
#[specta::specta]
pub fn overlay_resize_reset(st: State<'_, Shared>) -> Result<()> {
    st.settings
        .patch(SettingsPatch(serde_json::json!({ "overlay": { "size": null } })))?;
    st.place_overlay();
    Ok(())
}

fn save_place(st: &AppState, home: magnet::Home, mut overlay: serde_json::Value) {
    let display = st.settings.get().overlay.display;
    overlay["positions"] = serde_json::json!({
        display: { "x": home.rect.x, "y": home.rect.y, "bottom": home.bottom, "screen": home.screen }
    });
    let _ = st
        .settings
        .patch(SettingsPatch(serde_json::json!({ "overlay": overlay })));
}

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

#[tauri::command(async)]
#[specta::specta]
pub fn overlay_input_submit(st: State<'_, Shared>, text: String) -> Result<QaId> {
    let template_id = st.template.lock().clone();
    st.session.ask(AskRequest {
        template_id,
        typed_text: Some(text),
    })
}

pub fn remember_position(st: &Arc<AppState>) {
    let Ok(stealth) = st.stealth() else { return };
    let Some(place) = *st.overlay_place.lock() else {
        return;
    };
    let f = stealth.overlay.frame();
    if (f.x - place.frame.x).abs() < 1.0 && (f.y - place.frame.y).abs() < 1.0 {
        return;
    }
    let displays = stealth.overlay.display_frames();
    let home = magnet::Home::place(panel_of(f, place.above), &displays)
        .with_height(home_height(st) * native_scale(st));
    put_overlay(stealth, &home, f, &displays, true);
    *st.overlay_place.lock() = Some(crate::state::OverlayPlace {
        home,
        frame: f,
        above: place.above,
    });
    save_place(st, home, serde_json::json!({}));
    announce_layout(st);
}

fn home_height(st: &AppState) -> f64 {
    st.settings
        .get()
        .overlay
        .size
        .map_or(magnet::OVERLAY_DEFAULT.1, |s| s.h)
}

pub fn remember_pill_position(st: &Arc<AppState>) {
    let Ok(stealth) = st.stealth() else { return };
    let Some(p) = &stealth.pill else { return };
    let f = p.frame();
    let frames = p.display_frames();
    let c = (f.x + f.w / 2.0, f.y + f.h / 2.0);
    let Some(d) = magnet::display_for(c, &frames) else {
        return;
    };
    let key = magnet::display_key(&d);
    let _ = st.settings.patch(SettingsPatch(serde_json::json!({
        "overlay": { "pill_positions": { key: { "x": f.x, "y": f.y } } }
    })));
}

impl AppState {
    pub fn follow_displays(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        let spawned = std::thread::Builder::new()
            .name("lowk-displays".into())
            .spawn(move || {
                let mut last = Vec::new();
                let mut settle = false;
                loop {
                    std::thread::sleep(std::time::Duration::from_secs(1));
                    let Some(st) = weak.upgrade() else { return };
                    let Ok(stealth) = st.stealth() else { continue };
                    let now = stealth.overlay.display_frames();
                    let changed = !last.is_empty() && now != last;
                    if now.is_empty() || ((changed || settle) && st.overlay_held()) {
                        continue;
                    }
                    if changed || settle {
                        st.refit_overlay(&now);
                    }
                    settle = changed;
                    last = now;
                }
            });
        if let Err(e) = spawned {
            tracing::error!(%e, "displays are not followed");
        }
    }

    fn overlay_held(&self) -> bool {
        self.drag_origin.lock().is_some()
            || self.resize_origin.lock().is_some()
            || self
                .stealth()
                .is_ok_and(|s| s.controller.mode() == OverlayMode::Moving)
    }

    fn refit_overlay(&self, displays: &[Rect]) {
        let Ok(stealth) = self.stealth() else { return };
        let Some(place) = *self.overlay_place.lock() else {
            return;
        };
        let k = native_scale(self);
        let frame = place
            .home
            .panel(place.frame.h - place.above, magnet::OVERLAY_EDGE * k, displays);
        tracing::info!(
            displays = displays.len(),
            "displays changed, overlay placed again"
        );
        put_overlay(stealth, &place.home, frame, displays, true);
        *self.overlay_place.lock() = Some(crate::state::OverlayPlace {
            frame,
            above: 0.0,
            ..place
        });
        announce_layout(self);
        if stealth.pill.as_ref().is_some_and(|p| p.is_visible()) {
            crate::visibility::show_pill(self, stealth, &self.settings.get().overlay);
        }
    }

    pub fn place_overlay(&self) {
        let Ok(stealth) = self.stealth() else { return };
        let ov = self.settings.get().overlay;
        let frames = stealth.overlay.display_frames();
        let Some(primary) = frames.first().copied() else {
            return;
        };
        let k = native_scale(self);
        let size = ov.size.map_or(magnet::OVERLAY_DEFAULT, |s| (s.w, s.h));
        let (w, h) = magnet::clamp_overlay_size(size, (0.0, 0.0));
        let (w, h) = (w * k, h * k);
        let home = match ov.positions.get(&ov.display) {
            Some(p) => {
                let rect = Rect { x: p.x, y: p.y, w, h };
                p.bottom
                    .map(|bottom| magnet::Home {
                        rect,
                        bottom,
                        screen: p.screen,
                    })
                    .unwrap_or_else(|| magnet::Home::place(rect, &frames))
            }
            None => magnet::Home {
                rect: Rect {
                    x: primary.x + (primary.w - w) / 2.0,
                    y: primary.y + 48.0,
                    w,
                    h,
                },
                bottom: false,
                screen: Some(primary),
            },
        };
        let frame = home.panel(h, magnet::OVERLAY_EDGE * k, &frames);
        put_overlay(stealth, &home, frame, &frames, true);
        *self.overlay_place.lock() = Some(crate::state::OverlayPlace {
            home,
            frame,
            above: 0.0,
        });
        announce_layout(self);
    }
}

#[tauri::command(async)]
#[specta::specta]
pub fn overlay_tone(st: State<'_, Shared>) -> Result<Tone> {
    Ok(st.stealth()?.current_tone())
}
