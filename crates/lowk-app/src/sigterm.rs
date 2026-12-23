use lowk_session::Session;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tauri::AppHandle;

static GOT: AtomicI32 = AtomicI32::new(0);

extern "C" fn on_signal(sig: libc::c_int) {
    GOT.store(sig, Ordering::SeqCst);
}

pub fn name(sig: i32) -> &'static str {
    match sig {
        libc::SIGTERM => "SIGTERM",
        libc::SIGINT => "SIGINT",
        #[cfg(unix)]
        libc::SIGHUP => "SIGHUP",
        _ => "signal",
    }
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
                std::thread::sleep(Duration::from_secs(8));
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
