use lowk_session::Session;
use lowk_types::{AppEvent, ErrorCode, SessionPhase};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::mpsc::channel;
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Manager, Runtime};

static GOT: AtomicI32 = AtomicI32::new(0);
pub static QUITTING: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(sig: libc::c_int) {
    GOT.store(sig, Ordering::SeqCst);
}

pub const CLOSE_LIMIT: Duration = Duration::from_secs(18);

pub fn name(sig: i32) -> &'static str {
    match sig {
        libc::SIGTERM => "SIGTERM",
        libc::SIGINT => "SIGINT",
        #[cfg(unix)]
        libc::SIGHUP => "SIGHUP",
        _ => "signal",
    }
}

pub fn close_call(session: &Arc<Session>, limit: Duration) -> bool {
    if session.stuck().is_some() {
        return false;
    }
    let events = session.subscribe();
    let session = session.clone();
    let (done, closed) = channel();
    std::thread::spawn(move || {
        while session.stuck().is_none() && session.stop().is_err_and(|e| e.code == ErrorCode::SessionBusy) {
            let settled = events.iter().any(|e| {
                matches!(e, AppEvent::Session(s)
                    if s.stuck.is_some() || !matches!(s.phase, SessionPhase::Starting | SessionPhase::Stopping))
            });
            if !settled {
                break;
            }
        }
        let _ = done.send(session.stuck().is_none());
    });
    closed.recv_timeout(limit).unwrap_or(false)
}

pub fn on_exit<R: Runtime>(handle: &AppHandle<R>) {
    QUITTING.store(true, Ordering::SeqCst);
    if let Some(session) = handle.try_state::<Arc<Session>>() {
        if !close_call(&session, CLOSE_LIMIT) {
            tracing::warn!("the call could not be closed, leaving anyway");
        }
    }
    lowk_index::embedder::local::stop_workers();
}

pub fn install(handle: AppHandle, session: Arc<Session>) {
    // SAFETY: `on_signal` only performs an atomic store.
    unsafe {
        #[cfg(unix)]
        let sigs = [libc::SIGTERM, libc::SIGINT, libc::SIGHUP];
        #[cfg(not(unix))]
        let sigs = [libc::SIGTERM, libc::SIGINT];
        for s in sigs {
            libc::signal(s, on_signal as *const () as libc::sighandler_t);
        }
    }
    std::thread::Builder::new()
        .name("lowk-signal".into())
        .spawn(move || loop {
            std::thread::sleep(Duration::from_millis(100));
            let sig = GOT.load(Ordering::SeqCst);
            if sig == 0 {
                continue;
            }
            tracing::warn!(
                signal = name(sig),
                "stopped by a signal (kill/pkill/launchd), not a crash: saving the call and exiting"
            );
            std::thread::spawn(|| {
                std::thread::sleep(CLOSE_LIMIT);
                tracing::warn!("exit after signal timed out, leaving now");
                lowk_index::embedder::local::stop_workers();
                std::process::exit(0);
            });
            if session.stuck().is_none() {
                let _ = session.stop();
            }
            handle.exit(0);
            return;
        })
        .expect("spawn signal watcher");
}

#[cfg(test)]
mod tests {
    use super::*;
    use lowk_session::{CallRecorder, CallStore, SessionDeps};
    use lowk_types::test_support::FakeRetriever;
    use lowk_types::*;
    use std::sync::mpsc::{Receiver, Sender};
    use std::sync::Mutex;

    struct Inline;
    impl MainThread for Inline {
        fn run(&self, f: Box<dyn FnOnce() + Send>) {
            f()
        }
        fn is_main(&self) -> bool {
            true
        }
    }

    struct Gate {
        entered: Sender<()>,
        release: Receiver<()>,
        written: Arc<AtomicI32>,
    }
    impl CallRecorder for Gate {
        fn push(&mut self, _e: CallEntry) -> Result<()> {
            Ok(())
        }
        fn materialize(&mut self) -> Result<()> {
            Ok(())
        }
        fn finish(self: Box<Self>) -> Result<Option<CallMeta>> {
            self.entered.send(()).unwrap();
            self.release.recv().unwrap();
            self.written.fetch_add(1, Ordering::SeqCst);
            Ok(None)
        }
    }
    type Hold = (Sender<()>, Receiver<()>);
    struct GateStore(Mutex<Option<Gate>>, Mutex<Option<Hold>>);
    impl CallStore for GateStore {
        fn begin_call(&self, _new: NewCall) -> Result<(CallId, Box<dyn CallRecorder>)> {
            if let Some((entered, release)) = self.1.lock().unwrap().take() {
                entered.send(()).unwrap();
                release.recv().unwrap();
            }
            Ok((CallId::new(), Box::new(self.0.lock().unwrap().take().unwrap())))
        }
        fn folder_allows_cloud(&self, _: &lowk_types::FolderRef) -> Option<bool> {
            Some(true)
        }
    }

    struct Rig {
        session: Arc<Session>,
        entered: Receiver<()>,
        release: Sender<()>,
        written: Arc<AtomicI32>,
        _dir: tempfile::TempDir,
    }

    fn demo() -> StartOpts {
        StartOpts {
            scenario: None,
            title: None,
            folder: None,
            system: None,
            mic: None,
            demo: true,
            languages: None,
        }
    }

    fn rig(begin: Option<Hold>) -> Rig {
        rig_with(begin, |_| {})
    }

    fn rig_with(begin: Option<Hold>, configure: impl FnOnce(&mut SessionDeps)) -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let settings = Arc::new(lowk_store::FileSettingsStore::open(dir.path()).unwrap());
        let (entered_tx, entered) = channel();
        let (release, release_rx) = channel();
        let written = Arc::new(AtomicI32::new(0));
        let mut deps = SessionDeps::new(Arc::new(Inline), Arc::new(FakeRetriever), settings);
        let gate = Gate {
            entered: entered_tx,
            release: release_rx,
            written: written.clone(),
        };
        deps.store = Arc::new(GateStore(Mutex::new(Some(gate)), Mutex::new(begin)));
        deps.record_demo = true;
        configure(&mut deps);
        let session = Arc::new(Session::new(deps));
        Rig {
            session,
            entered,
            release,
            written,
            _dir: dir,
        }
    }

    fn recording() -> Rig {
        let r = rig(None);
        r.session.start(demo()).unwrap();
        r
    }

    #[test]
    fn leaving_while_a_call_is_starting_saves_it_once_it_has_started() {
        let (entered_tx, entered) = channel();
        let (begin, begin_rx) = channel();
        let r = rig(Some((entered_tx, begin_rx)));
        let s = r.session.clone();
        let starting = std::thread::spawn(move || s.start(demo()));
        entered.recv().unwrap();
        r.release.send(()).unwrap();
        let s = r.session.clone();
        let leaving = std::thread::spawn(move || close_call(&s, Duration::from_secs(8)));
        std::thread::sleep(Duration::from_millis(100));
        assert!(!leaving.is_finished(), "left while the call was starting");
        begin.send(()).unwrap();
        assert!(leaving.join().unwrap());
        starting.join().unwrap().unwrap();
        assert_eq!(r.written.load(Ordering::SeqCst), 1);
        assert_eq!(r.session.state().phase, SessionPhase::Idle);
    }

    #[test]
    fn the_exit_event_writes_the_call_the_app_holds() {
        let r = recording();
        r.release.send(()).unwrap();
        let app = tauri::test::mock_app();
        app.manage(r.session.clone());
        on_exit(app.handle());
        lowk_index::embedder::local::allow_workers();
        assert_eq!(r.written.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn leaving_during_a_call_writes_the_call_first() {
        let r = recording();
        r.release.send(()).unwrap();
        assert!(close_call(&r.session, Duration::from_secs(8)));
        assert_eq!(r.written.load(Ordering::SeqCst), 1);
        assert_eq!(r.session.state().phase, SessionPhase::Idle);
    }

    #[test]
    fn leaving_while_a_stop_is_saving_waits_for_it() {
        let r = recording();
        let s = r.session.clone();
        let stopping = std::thread::spawn(move || s.stop());
        r.entered.recv().unwrap();
        let s = r.session.clone();
        let leaving = std::thread::spawn(move || close_call(&s, Duration::from_secs(8)));
        std::thread::sleep(Duration::from_millis(100));
        assert!(
            !leaving.is_finished(),
            "left while the call file was being written"
        );
        r.release.send(()).unwrap();
        assert!(leaving.join().unwrap());
        stopping.join().unwrap().unwrap();
        assert_eq!(r.written.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn leaving_is_bounded_when_saving_hangs() {
        let r = recording();
        assert!(!close_call(&r.session, Duration::from_millis(200)));
        r.release.send(()).unwrap();
    }

    #[test]
    fn leaving_without_a_call_returns_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let settings = Arc::new(lowk_store::FileSettingsStore::open(dir.path()).unwrap());
        let session = Arc::new(Session::new(SessionDeps::new(
            Arc::new(Inline),
            Arc::new(FakeRetriever),
            settings,
        )));
        assert!(close_call(&session, Duration::from_secs(8)));
    }

    #[test]
    fn leaving_does_not_wait_for_a_stop_known_to_be_stuck() {
        let r = rig_with(None, |d| d.stuck_after = |_| Duration::from_millis(100));
        r.session.start(demo()).unwrap();
        let s = r.session.clone();
        let stopping = std::thread::spawn(move || s.stop());
        r.entered.recv().unwrap();
        let until = std::time::Instant::now() + Duration::from_secs(5);
        while r.session.stuck().is_none() {
            assert!(std::time::Instant::now() < until, "never reported stuck");
            std::thread::sleep(Duration::from_millis(10));
        }
        let t0 = std::time::Instant::now();
        let closed = close_call(&r.session, CLOSE_LIMIT);
        let waited = t0.elapsed();
        r.release.send(()).unwrap();
        stopping.join().unwrap().unwrap();
        assert!(!closed);
        assert!(waited < Duration::from_secs(2), "{waited:?}");
    }

    #[test]
    fn a_quit_already_waiting_leaves_as_soon_as_the_stop_is_reported_stuck() {
        let r = rig_with(None, |d| d.stuck_after = |_| Duration::from_millis(500));
        r.session.start(demo()).unwrap();
        let s = r.session.clone();
        let stopping = std::thread::spawn(move || s.stop());
        r.entered.recv().unwrap();
        let t0 = std::time::Instant::now();
        let closed = close_call(&r.session, CLOSE_LIMIT);
        let waited = t0.elapsed();
        r.release.send(()).unwrap();
        stopping.join().unwrap().unwrap();
        assert!(!closed);
        assert!(waited < Duration::from_secs(4), "{waited:?}");
    }
}
