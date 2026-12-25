use crate::state::{AppState, Shared};
use lowk_stealth::magnet;
use lowk_stealth::placement::{Intent, Native, Placement, Step};
use lowk_types::traits::CursorSource as _;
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
pub fn stealth_main_refused(st: State<'_, Shared>) -> bool {
    st.main_refused.load(std::sync::atomic::Ordering::SeqCst)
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
    if let Some(f) = st.code.lock().follower() {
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
pub fn overlay_escape(st: State<'_, Shared>) -> Result<()> {
    st.stealth()?.overlay.escape();
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn overlay_drag_start(st: State<'_, Shared>) -> Result<()> {
    geometry(&st, Intent::DragStart { cursor: cursor() }).map(drop)
}

#[tauri::command]
#[specta::specta]
pub fn overlay_drag_to(st: State<'_, Shared>) -> Result<()> {
    geometry(&st, Intent::DragTo { cursor: cursor() }).map(drop)
}

#[tauri::command]
#[specta::specta]
pub fn overlay_drag_end(st: State<'_, Shared>) -> Result<()> {
    geometry(&st, Intent::DragEnd).map(drop)
}

fn cursor() -> (f64, f64) {
    lowk_input::SystemCursor.position()
}

#[cfg(any(debug_assertions, feature = "qa"))]
pub fn drag_by(st: &Arc<AppState>, dx: f64, dy: f64) {
    on_main(st, move |st| {
        let _ = geometry(st, Intent::DragStart { cursor: (0.0, 0.0) });
        let _ = geometry(st, Intent::DragTo { cursor: (dx, dy) });
    });
}

fn native_scale(st: &AppState) -> f64 {
    let window = st.app.get_webview_window(lowk_stealth::OVERLAY);
    match window.and_then(|w| w.scale_factor().ok()) {
        Some(k) if cfg!(windows) => k,
        _ => 1.0,
    }
}

fn carry_out(st: &AppState, step: Step) -> Result<()> {
    let overlay = &st.stealth()?.overlay;
    match step.native {
        Some(Native::Frame { panel, window, clip }) => overlay.set_frame(panel, window, clip),
        Some(Native::Origin { x, y }) => overlay.set_origin(x, y),
        None => {}
    }
    if let Some(save) = step.save {
        let size = save.size.map(|(w, h)| serde_json::json!({ "w": w, "h": h }));
        save_place(st, save.home, size);
    }
    if !matches!(step.native, Some(Native::Origin { .. })) {
        announce_layout(st);
    }
    Ok(())
}

fn geometry(st: &AppState, intent: Intent) -> Result<OverlayLayout> {
    let displays = st.stealth()?.overlay.display_frames();
    let placed = |p: &mut Option<Placement>| {
        p.as_mut()
            .map(|p| (p.apply(intent, &displays), p.layout(&displays)))
            .ok_or_else(|| AppError::new(ErrorCode::Unknown).with_detail("overlay not placed yet"))
    };
    let (step, layout) = placed(&mut st.placement.lock())?;
    carry_out(st, step)?;
    Ok(layout)
}

fn layout_of(st: &AppState) -> Result<OverlayLayout> {
    let displays = st.stealth()?.overlay.display_frames();
    let placement = *st.placement.lock();
    placement
        .map(|p| p.layout(&displays))
        .ok_or_else(|| AppError::new(ErrorCode::Unknown).with_detail("overlay not placed yet"))
}

fn announce_layout(st: &AppState) {
    if let Ok(layout) = layout_of(st) {
        st.emitter
            .broadcast("overlay://layout", serde_json::json!(layout));
    }
}

pub(crate) fn on_main(st: &AppState, job: impl FnOnce(&Shared) + Send + 'static) {
    let app = st.app.clone();
    let queued = st.app.run_on_main_thread(move || {
        if let Some(st) = app.try_state::<Shared>() {
            job(&st);
        }
    });
    if let Err(e) = queued {
        tracing::warn!(%e, "overlay geometry job dropped");
    }
}

#[tauri::command]
#[specta::specta]
pub fn overlay_fit(st: State<'_, Shared>, height: f64, above: f64) -> Result<OverlayLayout> {
    geometry(&st, Intent::Fit { height, above })
}

#[tauri::command]
#[specta::specta]
pub fn overlay_resize_start(st: State<'_, Shared>, height: f64) -> Result<OverlayLayout> {
    geometry(&st, Intent::ResizeStart { height })
}

#[tauri::command]
#[specta::specta]
pub fn overlay_resize_to(st: State<'_, Shared>, dw: f64, dh: f64) -> Result<OverlayLayout> {
    geometry(&st, Intent::ResizeTo { dw, dh })
}

#[tauri::command]
#[specta::specta]
pub fn overlay_resize_end(st: State<'_, Shared>) -> Result<()> {
    geometry(&st, Intent::ResizeEnd).map(drop)
}

#[tauri::command]
#[specta::specta]
pub fn overlay_layout(st: State<'_, Shared>) -> Result<OverlayLayout> {
    layout_of(&st)
}

#[tauri::command]
#[specta::specta]
pub fn overlay_resize_reset(st: State<'_, Shared>) -> Result<()> {
    st.settings
        .patch(SettingsPatch(serde_json::json!({ "overlay": { "size": null } })))?;
    st.place_overlay();
    Ok(())
}

fn save_place(st: &AppState, home: magnet::Home, size: Option<serde_json::Value>) {
    let display = st.settings.get().overlay.display;
    let mut overlay = serde_json::json!({ "positions": {
        display: { "x": home.rect.x, "y": home.rect.y, "bottom": home.bottom, "screen": home.screen }
    } });
    if let Some(size) = size {
        overlay["size"] = size;
    }
    let _ = st
        .settings
        .patch(SettingsPatch(serde_json::json!({ "overlay": overlay })));
}

#[tauri::command]
#[specta::specta]
pub fn pill_drag_start(st: State<'_, Shared>) -> Result<()> {
    if let Some(p) = &st.stealth()?.pill {
        p.drag_start(cursor());
    }
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn pill_drag_to(st: State<'_, Shared>) -> Result<()> {
    if let Some(p) = &st.stealth()?.pill {
        p.drag_to(cursor());
    }
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn pill_drag_end(st: State<'_, Shared>) -> Result<()> {
    if st.stealth()?.pill.as_ref().is_some_and(|p| p.drag_end()) {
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

pub fn hold_started(st: &Arc<AppState>) {
    on_main(st, |st| {
        let _ = geometry(st, Intent::HoldStart);
    });
}

pub fn remember_position(st: &Arc<AppState>) {
    on_main(st, |st| {
        let Ok(stealth) = st.stealth() else { return };
        let frame = stealth.overlay.frame();
        let _ = geometry(st, Intent::Moved { frame });
    });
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
    let saved = st.settings.get().overlay.pill_positions;
    let _ = st
        .settings
        .patch(only_pill_position(saved.keys(), key, (f.x, f.y)));
}

fn only_pill_position<'a>(
    others: impl Iterator<Item = &'a String>,
    key: String,
    (x, y): (f64, f64),
) -> SettingsPatch {
    let mut positions: serde_json::Map<_, _> = others
        .map(|other| (other.clone(), serde_json::Value::Null))
        .collect();
    positions.insert(key, serde_json::json!({ "x": x, "y": y }));
    SettingsPatch(serde_json::json!({ "overlay": { "pill_positions": positions } }))
}

impl AppState {
    pub fn follow_displays(self: &Arc<Self>) {
        if let Ok(stealth) = self.stealth() {
            let weak = Arc::downgrade(self);
            stealth.overlay.on_hidden(Box::new(move || {
                if let Some(st) = weak.upgrade() {
                    on_main(&st, |st| {
                        let _ = geometry(st, Intent::Hidden);
                    });
                }
            }));
        }
        if let Ok(stealth) = self.stealth() {
            let weak = Arc::downgrade(self);
            stealth.overlay.on_displays_changed(Box::new(move || {
                if let Some(st) = weak.upgrade() {
                    st.after_this_event(AppState::refit_overlay);
                }
            }));
        }
    }

    pub fn rescale(self: &Arc<Self>, scale: f64) {
        self.after_this_event(move |st| {
            let Ok(stealth) = st.stealth() else { return };
            let frame = stealth.overlay.frame();
            let at = (frame.x, frame.y);
            let _ = geometry(st, Intent::Scale { scale, at });
        });
    }

    fn after_this_event(self: &Arc<Self>, job: impl FnOnce(&Shared) + Send + 'static) {
        let st = self.clone();
        self.driver.run(move || on_main(&st, job));
    }

    fn refit_overlay(self: &Arc<Self>) {
        tracing::info!("displays changed, overlay placed again");
        let _ = geometry(self, Intent::Displays);
        crate::visibility::settle(self);
    }

    pub fn place_overlay(&self) {
        on_main(self, |st| st.place_now());
    }

    fn place_now(&self) {
        let Ok(stealth) = self.stealth() else { return };
        let ov = self.settings.get().overlay;
        let frames = stealth.overlay.display_frames();
        let Some(primary) = frames.first().copied() else {
            return;
        };
        let k = native_scale(self);
        let own = ov.size.map(|s| (s.w, s.h));
        let (w, h) = magnet::clamp_overlay_size(own.unwrap_or(magnet::OVERLAY_DEFAULT), (0.0, 0.0));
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
        let own = own.map(|_| (w / k, h / k));
        let step = {
            let mut placement = self.placement.lock();
            match placement.as_mut() {
                Some(p) => p.apply(Intent::Place { home, own, scale: k }, &frames),
                None => {
                    let (p, step) = Placement::new(home, own, k, &frames);
                    *placement = Some(p);
                    step
                }
            }
        };
        let _ = carry_out(self, step);
    }
}

#[tauri::command(async)]
#[specta::specta]
pub fn overlay_tone(st: State<'_, Shared>) -> Result<Tone> {
    Ok(st.stealth()?.current_tone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_last_pill_position_is_remembered() {
        let mut s = Settings::default();
        for (key, at) in [("first", (1.0, 2.0)), ("second", (3.0, 4.0))] {
            let patch = only_pill_position(s.overlay.pill_positions.keys(), key.into(), at);
            s = s.apply_patch(&patch).unwrap();
            assert_eq!(s.overlay.pill_positions.keys().collect::<Vec<_>>(), [key]);
        }
    }
}
