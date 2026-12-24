use crate::state::{AppState, Shared};
use lowk_stealth::magnet;
use lowk_stealth::placement::{Intent, Native, Placement, Step};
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

#[tauri::command]
#[specta::specta]
pub fn overlay_drag_start(st: State<'_, Shared>) -> Result<()> {
    geometry(&st, Intent::DragStart).map(drop)
}

#[tauri::command]
#[specta::specta]
pub fn overlay_drag_to(st: State<'_, Shared>, dx: f64, dy: f64) -> Result<()> {
    geometry(&st, Intent::DragTo { dx, dy }).map(drop)
}

#[tauri::command]
#[specta::specta]
pub fn overlay_drag_end(st: State<'_, Shared>) -> Result<()> {
    geometry(&st, Intent::DragEnd).map(drop)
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

fn on_main(st: &AppState, job: impl FnOnce(&Shared) + Send + 'static) {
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

fn held(st: &AppState) -> bool {
    st.stealth()
        .is_ok_and(|s| s.controller.mode() == OverlayMode::Moving)
}

#[tauri::command]
#[specta::specta]
pub fn overlay_fit(st: State<'_, Shared>, height: f64, above: f64) -> Result<OverlayLayout> {
    let held = held(&st);
    geometry(&st, Intent::Fit { height, above, held })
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
    let f = st.stealth()?.pill.as_ref().map(|p| p.frame());
    *st.pill_drag_origin.lock() = f.map(|f| (f.x, f.y));
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn pill_drag_to(st: State<'_, Shared>, dx: f64, dy: f64) -> Result<()> {
    if let Some((x, y)) = *st.pill_drag_origin.lock() {
        if let Some(p) = &st.stealth()?.pill {
            p.set_origin(x + dx, y + dy);
        }
    }
    Ok(())
}

#[tauri::command]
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
    let _ = st.settings.patch(SettingsPatch(serde_json::json!({
        "overlay": { "pill_positions": { key: { "x": f.x, "y": f.y } } }
    })));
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
                    if now.is_empty() {
                        continue;
                    }
                    if changed || settle {
                        on_main(&st, AppState::refit_overlay);
                    }
                    settle = changed;
                    last = now;
                }
            });
        if let Err(e) = spawned {
            tracing::error!(%e, "displays are not followed");
        }
    }

    fn refit_overlay(self: &Arc<Self>) {
        let Ok(stealth) = self.stealth() else { return };
        tracing::info!("displays changed, overlay placed again");
        let held = held(self);
        let _ = geometry(self, Intent::Displays { held });
        if stealth.pill.as_ref().is_some_and(|p| p.is_visible()) {
            crate::visibility::show_pill(self, stealth, &self.settings.get().overlay);
        }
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
