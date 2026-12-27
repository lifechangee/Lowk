use lowk_types::{AppEvent, EventSink, OverlayEvent, OverlayMode, Stream, SttEvent, SttKind, UttId};
use parking_lot::Mutex;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Emitter, EventTarget};

const OVERLAY: &str = "overlay";
const MAIN: &str = "main";
const PILL: &str = "pill";

type StoreTap = Box<dyn Fn(&lowk_types::StoreChange) + Send + Sync>;

pub struct UiEmitter {
    app: AppHandle,
    pending: Mutex<HashMap<(Stream, UttId), SttEvent>>,
    store_tap: std::sync::OnceLock<StoreTap>,
    was_interactive: AtomicBool,
}

fn payload(ev: &AppEvent) -> Value {
    let v = |r: serde_json::Result<Value>| r.unwrap_or(Value::Null);
    match ev {
        AppEvent::Stt(e) => v(serde_json::to_value(e)),
        AppEvent::Session(e) => v(serde_json::to_value(e)),
        AppEvent::Llm(e) => v(serde_json::to_value(e)),
        AppEvent::Overlay(OverlayEvent::Mode(m)) => json!({ "mode": m }),
        AppEvent::Overlay(OverlayEvent::Tone(t)) => v(serde_json::to_value(t)),
        AppEvent::Stealth(e) => v(serde_json::to_value(e)),
        AppEvent::Bind(e) => v(serde_json::to_value(e)),
        AppEvent::Perm { kind, state } => json!({ "kind": kind, "state": state }),
        AppEvent::Queue(e) => v(serde_json::to_value(e)),
        AppEvent::Store(e) => v(serde_json::to_value(e)),
        AppEvent::Level(e) => v(serde_json::to_value(e)),
        AppEvent::MyAnswer(e) => v(serde_json::to_value(e)),
        AppEvent::SttError(e) => v(serde_json::to_value(e)),
        AppEvent::SttRecovered(stream) => json!({ "stream": stream }),
        AppEvent::SttLoading(l) => json!({ "loading": l }),
        AppEvent::EngineProgress(e) => v(serde_json::to_value(e)),
        AppEvent::SttBehind(b) => v(serde_json::to_value(b)),
        AppEvent::Notice(code) => json!({ "code": code }),
        AppEvent::Ingest(e) => v(serde_json::to_value(e)),
        AppEvent::Index(e) => v(serde_json::to_value(e)),
        AppEvent::Summary(e) => v(serde_json::to_value(e)),
        AppEvent::Retx(e) => v(serde_json::to_value(e)),
        AppEvent::AiHealth { issue, service } => json!({ "issue": issue, "service": service }),
    }
}

fn targets(ev: &AppEvent) -> &'static [&'static str] {
    match ev {
        AppEvent::Overlay(_) => &[OVERLAY],
        AppEvent::Session(_) | AppEvent::Stealth(_) => &[OVERLAY, MAIN, PILL],
        AppEvent::Bind(_) | AppEvent::Store(_) => &[MAIN],
        AppEvent::Ingest(_) | AppEvent::Index(_) | AppEvent::Summary(_) | AppEvent::Retx(_) => &[MAIN],
        _ => &[OVERLAY, MAIN],
    }
}

fn label_filter<'a>(labels: &'a [&'a str]) -> impl Fn(&EventTarget) -> bool + 'a {
    move |t| match t {
        EventTarget::WebviewWindow { label }
        | EventTarget::Webview { label }
        | EventTarget::Window { label }
        | EventTarget::AnyLabel { label } => labels.contains(&label.as_str()),
        _ => false,
    }
}

impl UiEmitter {
    pub fn new(app: AppHandle) -> Arc<Self> {
        let e = Arc::new(Self {
            app,
            pending: Mutex::new(HashMap::new()),
            store_tap: std::sync::OnceLock::new(),
            was_interactive: AtomicBool::new(false),
        });
        let weak = Arc::downgrade(&e);
        std::thread::Builder::new()
            .name("lowk-emit".into())
            .spawn(move || loop {
                std::thread::sleep(Duration::from_millis(50));
                let Some(e) = weak.upgrade() else { return };
                e.flush_partials();
            })
            .expect("spawn emitter");
        e
    }

    fn send(&self, name: &str, targets: &[&str], p: &Value) {
        let _ = self.app.emit_filter(name, p.clone(), label_filter(targets));
    }

    fn flush_partials(&self) {
        let mut g = self.pending.lock();
        if g.is_empty() {
            return;
        }
        for (_, e) in g.drain() {
            let ev = AppEvent::Stt(e);
            self.send(ev.name(), targets(&ev), &payload(&ev));
        }
    }

    pub fn to_main(&self, name: &str, p: Value) {
        self.send(name, &[MAIN], &p);
    }

    pub fn set_store_tap(&self, f: StoreTap) {
        let _ = self.store_tap.set(f);
    }

    pub fn broadcast(&self, name: &str, p: Value) {
        self.send(name, &[OVERLAY, MAIN, PILL], &p);
    }
}

fn interactive_edge(was: &AtomicBool, m: OverlayMode) -> bool {
    match m {
        OverlayMode::Interactive => !was.swap(true, Ordering::SeqCst),
        OverlayMode::Passive => was.swap(false, Ordering::SeqCst),
        OverlayMode::Hover | OverlayMode::Moving => false,
    }
}

impl EventSink for UiEmitter {
    fn emit(&self, ev: AppEvent) {
        #[cfg(any(windows, target_os = "macos"))]
        if let AppEvent::Stealth(s) = &ev {
            crate::tray::stealth_changed(&self.app, s);
        }
        if let AppEvent::Overlay(OverlayEvent::Mode(m)) = &ev {
            if interactive_edge(&self.was_interactive, *m) {
                lowk_input::platform::request_resync();
            }
        }
        if let AppEvent::Store(c) = &ev {
            if let Some(t) = self.store_tap.get() {
                t(c);
            }
        }
        if let AppEvent::Stt(e) = &ev {
            let key = (e.stream, e.utt);
            let mut g = self.pending.lock();
            if e.kind == SttKind::Partial {
                g.insert(key, e.clone());
                return;
            }
            g.remove(&key);
            self.send(ev.name(), targets(&ev), &payload(&ev));
            return;
        }
        self.send(ev.name(), targets(&ev), &payload(&ev));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_matches_only_named_labels() {
        let f = label_filter(&[OVERLAY, MAIN]);
        assert!(f(&EventTarget::webview_window("overlay")));
        assert!(f(&EventTarget::webview_window("main")));
        assert!(!f(&EventTarget::webview_window("pill")));
        assert!(!f(&EventTarget::Any));
    }

    #[test]
    fn only_switching_typing_mode_on_or_off_asks_the_hooks_to_resync() {
        let was = AtomicBool::new(false);
        assert!(!interactive_edge(&was, OverlayMode::Passive), "already passive");
        assert!(!interactive_edge(&was, OverlayMode::Hover));
        assert!(interactive_edge(&was, OverlayMode::Interactive));
        assert!(!interactive_edge(&was, OverlayMode::Interactive), "repeat");
        assert!(
            !interactive_edge(&was, OverlayMode::Moving),
            "a move is not a switch"
        );
        assert!(!interactive_edge(&was, OverlayMode::Hover));
        assert!(interactive_edge(&was, OverlayMode::Passive));
        assert!(!interactive_edge(&was, OverlayMode::Passive));
    }

    #[test]
    fn notice_reaches_the_overlay_as_well_as_the_main_window() {
        let t = targets(&AppEvent::Notice(lowk_types::ErrorCode::Io));
        assert!(t.contains(&OVERLAY) && t.contains(&MAIN));
    }

    #[test]
    fn send_is_a_single_emit_call() {
        let src = include_str!("emitter.rs");
        let code = src.split("#[cfg(test)]").next().unwrap();
        assert!(
            !code.contains(".emit_to("),
            "loop of emit_to duplicates deliveries to Any listeners"
        );
    }
}
