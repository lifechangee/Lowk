use lowk_session::Session;
use lowk_types::{AppEvent, ErrorCode, SessionPhase};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::mpsc::channel;
use std::sync::Arc;
use std::time::Duration;
use tauri::AppHandle;

static GOT: AtomicI32 = AtomicI32::new(0);

extern "C" fn on_signal(sig: libc::c_int) {
    GOT.store(sig, Ordering::SeqCst);
}

pub const CLOSE_LIMIT: Duration = Duration::from_secs(8);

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
    let events = session.subscribe();
    let session = session.clone();
    let (done, closed) = channel();
    std::thread::spawn(move || {
        while session.stop().is_err_and(|e| e.code == ErrorCode::SessionBusy) {
            let settled = events.iter().any(|e| {
                matches!(e, AppEvent::Session(s)
                    if !matches!(s.phase, SessionPhase::Starting | SessionPhase::Stopping))
            });
            if !settled {
                break;
            }
        }
        let _ = done.send(());
    });
    closed.recv_timeout(limit).is_ok()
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
            let _ = session.stop();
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
    struct GateStore(Mutex<Option<Gate>>);
    impl CallStore for GateStore {
        fn begin_call(&self, _new: NewCall) -> Result<(CallId, Box<dyn CallRecorder>)> {
            Ok((CallId::new(), Box::new(self.0.lock().unwrap().take().unwrap())))
        }
    }

    struct Rig {
        session: Arc<Session>,
        entered: Receiver<()>,
        release: Sender<()>,
        written: Arc<AtomicI32>,
        _dir: tempfile::TempDir,
    }

    fn recording() -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let settings = Arc::new(lowk_store::FileSettingsStore::open(dir.path()).unwrap());
        let (entered_tx, entered) = channel();
        let (release, release_rx) = channel();
        let written = Arc::new(AtomicI32::new(0));
        let mut deps = SessionDeps::new(Arc::new(Inline), Arc::new(FakeRetriever), settings);
        deps.store = Arc::new(GateStore(Mutex::new(Some(Gate {
            entered: entered_tx,
            release: release_rx,
            written: written.clone(),
        }))));
        deps.record_demo = true;
        let session = Arc::new(Session::new(deps));
        session
            .start(StartOpts {
                scenario: None,
                title: None,
                folder: None,
                system: None,
                mic: None,
                demo: true,
                languages: None,
            })
            .unwrap();
        Rig {
            session,
            entered,
            release,
            written,
            _dir: dir,
        }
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
}
