use crate::state::{AppState, Driver};
use lowk_capture::area::{self as geo, AreaDisplay};
use lowk_input::SystemCursor;
use lowk_types::*;
use parking_lot::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};

pub const AREA_LABEL: &str = lowk_stealth::AREA;
const OPEN_TIMEOUT: Duration = Duration::from_secs(45);

struct Open {
    display: AreaDisplay,
    gen: u64,
}
static OPEN: Mutex<Option<Open>> = Mutex::new(None);
static GEN: AtomicU64 = AtomicU64::new(1);

fn displays(app: &AppHandle) -> Vec<AreaDisplay> {
    app.available_monitors()
        .unwrap_or_default()
        .iter()
        .map(|m| {
            let s = m.scale_factor().max(0.1);
            let (p, z) = (m.position(), m.size());
            let (px, py, pw, ph) = (
                f64::from(p.x),
                f64::from(p.y),
                f64::from(z.width),
                f64::from(z.height),
            );
            AreaDisplay {
                points: Rect {
                    x: px / s,
                    y: py / s,
                    w: pw / s,
                    h: ph / s,
                },
                scale: s,
                px_origin: (px, py),
            }
        })
        .collect()
}

pub(crate) fn lang(st: &AppState) -> &'static str {
    match st.settings.get().ui.language {
        UiLanguage::Ru => "ru",
        UiLanguage::En => "en",
        UiLanguage::Auto => {
            if lowk_platform::locale::system()
                .trim()
                .to_lowercase()
                .starts_with("ru")
            {
                "ru"
            } else {
                "en"
            }
        }
    }
}

fn place(w: &tauri::WebviewWindow, d: &AreaDisplay) {
    #[cfg(windows)]
    {
        use tauri::{PhysicalPosition, PhysicalSize};
        let pos = PhysicalPosition::new(d.px_origin.0.round() as i32, d.px_origin.1.round() as i32);
        let _ = w.set_position(pos);
        let _ = w.set_size(PhysicalSize::new(
            (d.points.w * d.scale).round() as u32,
            (d.points.h * d.scale).round() as u32,
        ));
        let _ = w.set_position(pos);
    }
    #[cfg(not(windows))]
    {
        use tauri::{LogicalPosition, LogicalSize};
        let _ = w.set_size(LogicalSize::new(d.points.w, d.points.h));
        let _ = w.set_position(LogicalPosition::new(d.points.x, d.points.y));
    }
    let _ = w.set_cursor_icon(tauri::CursorIcon::Default);
}

fn log_placed(w: &tauri::WebviewWindow, d: &AreaDisplay) {
    let (Ok(p), Ok(z), Ok(s)) = (w.outer_position(), w.outer_size(), w.scale_factor()) else {
        return;
    };
    let off = |got: f64, want: f64| (got / s - want).round() as i64;
    tracing::info!(
        dx = off(f64::from(p.x), d.points.x),
        dy = off(f64::from(p.y), d.points.y),
        dw = off(f64::from(z.width), d.points.w),
        dh = off(f64::from(z.height), d.points.h),
        "area window placed"
    );
}

pub fn open(st: &Arc<AppState>) -> Result<()> {
    #[cfg(target_os = "macos")]
    if lowk_platform::perm::status(PermKind::ScreenRecording) != PermState::Granted {
        return Err(AppError::new(ErrorCode::PermScreenRecording));
    }
    let area = st
        .stealth()?
        .area
        .as_ref()
        .ok_or_else(|| AppError::new(ErrorCode::StealthUnavailable).with_detail("area window"))?;
    let mut slot = OPEN.lock();
    if slot.is_some() {
        return Ok(());
    }
    let ds = displays(&st.app);
    let idx = geo::display_at(&ds, SystemCursor.position(), cfg!(windows))
        .ok_or_else(|| AppError::new(ErrorCode::NotFound).with_detail("no display"))?;
    let display = ds[idx];
    let w = st
        .app
        .get_webview_window(AREA_LABEL)
        .ok_or_else(|| AppError::new(ErrorCode::StealthUnavailable).with_detail("area window"))?;
    place(&w, &display);
    let keys = area.open()?;
    let gen = GEN.fetch_add(1, Ordering::SeqCst);
    *slot = Some(Open { display, gen });
    drop(slot);
    log_placed(&w, &display);
    let _ = w.emit(
        "area://open",
        serde_json::json!({ "lang": lang(st), "keys": keys, "w": display.points.w, "h": display.points.h }),
    );
    let st2 = st.clone();
    std::thread::spawn(move || {
        std::thread::sleep(OPEN_TIMEOUT);
        if OPEN.lock().as_ref().is_some_and(|o| o.gen == gen) {
            tracing::info!("area selection timed out");
            cancel(&st2);
        }
    });
    Ok(())
}

fn close(st: &AppState) {
    st.input.lock().reset_holds();
    if let Some(a) = st.stealth.get().and_then(|s| s.area.as_ref()) {
        a.close();
    }
}

pub fn closed_by_window(driver: &Driver, cancel: impl FnOnce() + Send + 'static) {
    driver.run(cancel);
}

pub fn cancel(st: &AppState) {
    if OPEN.lock().take().is_some() {
        close(st);
    }
}

pub fn confirm(st: &Arc<AppState>, local: Rect) -> Result<()> {
    let Some(open) = OPEN.lock().take() else {
        return Ok(());
    };
    close(st);
    let pick = geo::resolve(&open.display, local)
        .ok_or_else(|| AppError::new(ErrorCode::InvalidArgument).with_detail("area too small"))?;
    let rect = if cfg!(windows) { pick.pixels } else { pick.points };
    let r = crate::commands::capture::capture_area_into_queue(st, rect);
    if let Err(e) = &r {
        tracing::warn!(%e, "area screenshot failed");
        if e.code == ErrorCode::PermScreenRecording {
            st.emitter.broadcast(
                "binds://failed",
                serde_json::json!({ "action": ActionId::ScreenshotArea, "perm": "screen_recording" }),
            );
        }
    }
    r.map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_close_never_waits_for_the_input_lock_on_the_main_thread() {
        let lock = Arc::new(Mutex::new(()));
        let held = lock.lock();
        let (done, returned) = std::sync::mpsc::channel();
        let theirs = lock.clone();
        std::thread::spawn(move || {
            let driver = Driver::new();
            closed_by_window(&driver, move || drop(theirs.lock()));
            let _ = done.send(());
        });
        assert!(returned.recv_timeout(Duration::from_secs(5)).is_ok());
        drop(held);
    }
}
