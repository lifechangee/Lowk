use crate::emitter::UiEmitter;
use crate::state::{AppState, Shared};
use lowk_capture::CapturedShot;
use lowk_session::ShotSource;
use lowk_types::CursorSource;
use lowk_types::*;
use parking_lot::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
#[cfg(windows)]
use tauri::Manager;
use tauri::State;

pub const MAX_QUEUE: usize = 12;

#[cfg(windows)]
fn own_windows(st: &AppState) -> Vec<isize> {
    st.app
        .webview_windows()
        .values()
        .filter_map(|w| w.hwnd().ok())
        .map(|h| h.0 as isize)
        .collect()
}
#[cfg(not(windows))]
fn own_windows(st: &AppState) -> Vec<isize> {
    let _ = st;
    vec![]
}

pub struct ShotQueue {
    q: Mutex<Vec<CapturedShot>>,
    next_id: AtomicU64,
    emitter: Arc<UiEmitter>,
    grab: OnceLock<Box<dyn Fn() -> Result<Vec<CapturedShot>> + Send + Sync>>,
}

impl ShotQueue {
    pub fn new(emitter: Arc<UiEmitter>) -> Self {
        Self {
            q: Mutex::new(vec![]),
            next_id: AtomicU64::new(1),
            emitter,
            grab: OnceLock::new(),
        }
    }

    pub fn set_grab(&self, f: Box<dyn Fn() -> Result<Vec<CapturedShot>> + Send + Sync>) {
        let _ = self.grab.set(f);
    }

    pub fn lock(&self) -> parking_lot::MutexGuard<'_, Vec<CapturedShot>> {
        self.q.lock()
    }

    fn emit(&self) {
        let ev = {
            let q = self.q.lock();
            AppEvent::Queue(QueueState {
                shots: q.len() as u32,
                thumbs: q.iter().map(|s| s.thumb.clone()).collect(),
            })
        };
        self.emitter.emit(ev);
    }

    pub fn push(&self, shots: Vec<CapturedShot>) -> Vec<QueuedImage> {
        let mut added = Vec::new();
        {
            let mut q = self.q.lock();
            for mut s in shots {
                s.id = self.next_id.fetch_add(1, Ordering::SeqCst);
                added.push(queued(&s));
                q.push(s);
            }
            let n = q.len();
            if n > MAX_QUEUE {
                q.drain(..n - MAX_QUEUE);
            }
        }
        self.emit();
        added
    }
}

fn queued(s: &CapturedShot) -> QueuedImage {
    QueuedImage {
        id: s.id,
        index: s.index,
        primary: s.primary,
        width: s.width,
        height: s.height,
        png: s.png.clone(),
        send: lowk_types::SentImage {
            id: s.id,
            ..s.send.clone()
        },
    }
}

impl ShotSource for ShotQueue {
    fn peek(&self) -> Vec<QueuedImage> {
        self.q.lock().iter().map(queued).collect()
    }
    fn capture_if_empty(&self) -> Vec<QueuedImage> {
        let Some(grab) = self.grab.get() else {
            return vec![];
        };
        match grab() {
            Ok(mut shots) => {
                for s in &mut shots {
                    s.id = self.next_id.fetch_add(1, Ordering::SeqCst);
                }
                shots.iter().map(queued).collect()
            }
            Err(e) => {
                tracing::warn!(code = ?e.code, "vision template: no screenshot taken");
                vec![]
            }
        }
    }
    fn consume(&self, ids: &[u64]) {
        let changed = {
            let mut q = self.q.lock();
            let n = q.len();
            q.retain(|s| !ids.contains(&s.id));
            q.len() != n
        };
        if changed {
            self.emit();
        }
    }
    fn clear(&self) {
        let changed = {
            let mut q = self.q.lock();
            let had = !q.is_empty();
            q.clear();
            had
        };
        if changed {
            self.emit();
        }
    }
}

fn grab_now(st: &AppState) -> Result<Vec<CapturedShot>> {
    #[cfg(target_os = "macos")]
    if lowk_platform::perm::status(PermKind::ScreenRecording) != PermState::Granted {
        return Err(AppError::new(ErrorCode::PermScreenRecording));
    }
    let own = own_windows(st);
    let mode = st.settings.get().capture.monitors;
    let mouse = Some(lowk_input::SystemCursor.position());
    lowk_capture::capture_all(&own, mode, mouse)
}

pub fn capture_into_queue(st: &Arc<AppState>) -> Result<u32> {
    let shots = grab_now(st)?;
    let added = st.shots.push(shots);
    st.session.record_screenshots(&added);
    Ok(st.shots.lock().len() as u32)
}

pub fn grab_for_ask(st: &Arc<AppState>) -> Result<Vec<CapturedShot>> {
    grab_now(st)
}

pub fn capture_area_into_queue(st: &Arc<AppState>, rect: Rect) -> Result<u32> {
    #[cfg(target_os = "macos")]
    if lowk_platform::perm::status(PermKind::ScreenRecording) != PermState::Granted {
        return Err(AppError::new(ErrorCode::PermScreenRecording));
    }
    let shot = lowk_capture::capture_area(&own_windows(st), rect)?;
    let added = st.shots.push(vec![shot]);
    st.session.record_screenshots(&added);
    Ok(st.shots.lock().len() as u32)
}

pub fn clear_queue(st: &AppState) {
    ShotSource::clear(&*st.shots);
}

#[tauri::command(async)]
#[specta::specta]
pub fn capture_screenshot(st: State<'_, Shared>) -> Result<u32> {
    capture_into_queue(&st)
}

#[tauri::command(async)]
#[specta::specta]
pub fn queue_clear(st: State<'_, Shared>) -> Result<()> {
    clear_queue(&st);
    Ok(())
}

#[tauri::command(async)]
#[specta::specta]
pub fn area_confirm(st: State<'_, Shared>, rect: Rect) -> Result<()> {
    crate::area::confirm(&st, rect)
}

#[tauri::command(async)]
#[specta::specta]
pub fn area_cancel(st: State<'_, Shared>) -> Result<()> {
    crate::area::cancel(&st);
    Ok(())
}

#[cfg(feature = "qa")]
pub fn queue_png_sizes(st: &AppState) -> Vec<(u32, u32, usize)> {
    st.shots
        .lock()
        .iter()
        .map(|s| (s.width, s.height, s.png.len()))
        .collect()
}

#[cfg(feature = "qa")]
pub fn queue_png_b64(st: &AppState, i: usize) -> Option<String> {
    st.shots.lock().get(i).map(|s| lowk_capture::base64(&s.png))
}
