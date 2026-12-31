use crate::backend::{unavailable, Readback, WindowBackend};
use crate::policy::WindowPolicy;
use lowk_types::{AppError, AppEvent, ErrorCode, EventSink, MainThread, Result, StealthStatus};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;

pub fn run_main_sync<R: Send + 'static>(
    main: &Arc<dyn MainThread>,
    f: impl FnOnce() -> R + Send + 'static,
) -> R {
    if main.is_main() {
        return f();
    }
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    main.run(Box::new(move || {
        let _ = tx.send(f());
    }));
    rx.recv().expect("main thread dropped the job")
}

struct Win {
    policy: Mutex<WindowPolicy>,
    backend: Arc<dyn WindowBackend>,
    visible: AtomicBool,
    was_visible: AtomicBool,
    verify_inflight: AtomicBool,
}

#[derive(Default)]
struct Notifier {
    sink: Mutex<Option<Arc<dyn EventSink>>>,
    last: Mutex<Option<StealthStatus>>,
}

struct Inner {
    main: Arc<dyn MainThread>,
    wins: Mutex<HashMap<String, Arc<Win>>>,
    status: Mutex<HashMap<String, StealthStatus>>,
    panic: AtomicBool,
    notifier: Notifier,
    unshielded: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}

#[derive(Clone)]
pub struct StealthGuard {
    inner: Arc<Inner>,
}

impl StealthGuard {
    pub fn new(main: Arc<dyn MainThread>) -> Self {
        Self {
            inner: Arc::new(Inner {
                main,
                wins: Mutex::new(HashMap::new()),
                status: Mutex::new(HashMap::new()),
                panic: AtomicBool::new(false),
                notifier: Notifier::default(),
                unshielded: Mutex::new(None),
            }),
        }
    }

    pub fn set_sink(&self, sink: Arc<dyn EventSink>) {
        *self.inner.notifier.sink.lock() = Some(sink);
    }

    pub fn on_unshielded(&self, then: Arc<dyn Fn() + Send + Sync>) {
        *self.inner.unshielded.lock() = Some(then);
    }

    pub fn protect_backend(
        &self,
        label: &str,
        policy: WindowPolicy,
        backend: Arc<dyn WindowBackend>,
    ) -> Result<()> {
        let win = Arc::new(Win {
            policy: Mutex::new(policy),
            backend,
            visible: AtomicBool::new(false),
            was_visible: AtomicBool::new(false),
            verify_inflight: AtomicBool::new(false),
        });
        self.inner.wins.lock().insert(label.to_string(), win.clone());
        let this = self.clone();
        let label2 = label.to_string();
        let r = run_main_sync(&self.inner.main, move || {
            win.backend.prepare(&policy)?;
            let r = this.apply_core(&win);
            this.record(&label2, &r);
            r.map(|_| ())
        });
        if let Err(e) = &r {
            tracing::error!(label, %e, "protect failed");
        }
        r
    }

    pub fn unprotect(&self, label: &str) {
        self.inner.wins.lock().remove(label);
        self.inner.status.lock().remove(label);
    }

    pub fn set_policy(&self, label: &str, policy: WindowPolicy) -> Result<()> {
        let win = self.win(label)?;
        *win.policy.lock() = policy;
        let r = self.apply(label);
        if r.is_err() && policy.is_stealth() && policy.capture_excluded {
            let w = win.clone();
            run_main_sync(&self.inner.main, move || w.backend.hide());
            win.visible.store(false, Ordering::SeqCst);
            tracing::error!(label, "exclusion could not be re-applied, window hidden");
        }
        r
    }

    pub fn capture_excluded(&self, label: &str) -> Option<bool> {
        self.win(label).ok().map(|w| w.policy.lock().capture_excluded)
    }

    pub fn apply(&self, label: &str) -> Result<()> {
        let win = self.win(label)?;
        let this = self.clone();
        let label2 = label.to_string();
        run_main_sync(&self.inner.main, move || {
            let r = this.apply_core(&win);
            this.record(&label2, &r);
            r.map(|_| ())
        })
    }

    pub fn verify(&self, label: &str) -> StealthStatus {
        let Ok(win) = self.win(label) else {
            return StealthStatus::Unavailable("unknown window".into());
        };
        run_main_sync(&self.inner.main, move || verify_core(&win))
    }

    pub fn show(&self, label: &str) -> Result<()> {
        let win = self.win(label)?;
        let policy = *win.policy.lock();
        if policy.is_stealth() && self.inner.panic.load(Ordering::SeqCst) {
            win.was_visible.store(true, Ordering::SeqCst);
            tracing::info!(label, "show blocked by panic hide");
            return Ok(());
        }
        let this = self.clone();
        let label2 = label.to_string();
        run_main_sync(&self.inner.main, move || this.show_core(&label2, &win))
    }

    pub fn hide(&self, label: &str) {
        if let Ok(win) = self.win(label) {
            win.visible.store(false, Ordering::SeqCst);
            win.was_visible.store(false, Ordering::SeqCst);
            run_main_sync(&self.inner.main, move || win.backend.hide());
        }
    }

    pub fn is_visible(&self, label: &str) -> bool {
        self.win(label)
            .map(|w| w.visible.load(Ordering::SeqCst))
            .unwrap_or(false)
    }

    pub fn panic_active(&self) -> bool {
        self.inner.panic.load(Ordering::SeqCst)
    }

    pub fn set_panic(&self, engage: bool) {
        let this = self.clone();
        let job = move || {
            if this.inner.panic.swap(engage, Ordering::SeqCst) == engage {
                return;
            }
            let wins: Vec<(String, Arc<Win>)> = this
                .inner
                .wins
                .lock()
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            for (label, w) in wins {
                let policy = *w.policy.lock();
                if !policy.is_stealth() {
                    continue;
                }
                if engage {
                    w.was_visible
                        .store(w.visible.swap(false, Ordering::SeqCst), Ordering::SeqCst);
                    w.backend.hide();
                } else if w.was_visible.swap(false, Ordering::SeqCst) {
                    if let Err(e) = this.show_core(&label, &w) {
                        tracing::error!(%label, %e, "re-show after panic failed closed");
                    }
                }
            }
        };
        run_main_sync(&self.inner.main, job);
    }

    pub fn on_policy_change(&self) {
        let this = self.clone();
        let job = move || {
            let wins: Vec<(String, Arc<Win>)> = this
                .inner
                .wins
                .lock()
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            for (label, w) in wins {
                this.reassert_core(&label, &w);
            }
        };
        if self.inner.main.is_main() {
            job()
        } else {
            self.inner.main.run(Box::new(job));
        }
    }

    pub fn watchdog_tick(&self) {
        let wins: Vec<(String, Arc<Win>)> = self
            .inner
            .wins
            .lock()
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        for (label, w) in wins {
            let policy = *w.policy.lock();
            let beside = policy.capture_excluded && !policy.is_stealth();
            if !(beside || w.visible.load(Ordering::SeqCst)) || w.verify_inflight.swap(true, Ordering::SeqCst)
            {
                continue;
            }
            let this = self.clone();
            self.inner.main.run(Box::new(move || {
                if !beside || (w.backend.is_visible() && !w.backend.verify(&policy).matches(&policy)) {
                    this.reassert_core(&label, &w);
                }
                w.verify_inflight.store(false, Ordering::SeqCst);
            }));
        }
    }

    pub fn spawn_watchdog(&self, interval: Duration) -> std::thread::JoinHandle<()> {
        let weak: Weak<Inner> = Arc::downgrade(&self.inner);
        std::thread::Builder::new()
            .name("lowk-stealth-watchdog".into())
            .spawn(move || loop {
                std::thread::sleep(interval);
                let Some(inner) = weak.upgrade() else { return };
                StealthGuard { inner }.watchdog_tick();
            })
            .expect("spawn watchdog")
    }

    pub fn status(&self) -> StealthStatus {
        let st = self.inner.status.lock();
        let wins = self.inner.wins.lock();
        let mut worst = StealthStatus::Verified;
        for (label, w) in wins.iter() {
            let p = *w.policy.lock();
            if !p.is_stealth() {
                continue;
            }
            if !p.capture_excluded {
                if worst == StealthStatus::Verified {
                    worst = StealthStatus::Degraded("overlay is visible to capture by the setting".into());
                }
                continue;
            }
            match st.get(label) {
                Some(s @ StealthStatus::Unavailable(_)) => return s.clone(),
                Some(s @ StealthStatus::Degraded(_)) => worst = s.clone(),
                Some(StealthStatus::Verified) => {}
                None => worst = StealthStatus::Degraded(format!("{label}: not verified yet")),
            }
        }
        worst
    }

    fn win(&self, label: &str) -> Result<Arc<Win>> {
        self.inner
            .wins
            .lock()
            .get(label)
            .cloned()
            .ok_or_else(|| AppError::new(ErrorCode::NotFound).with_detail(format!("window {label}")))
    }

    fn apply_core(&self, win: &Win) -> Result<Readback> {
        let policy = *win.policy.lock();
        let r = (|| {
            let mut rb = win.backend.apply(&policy)?;
            if !rb.matches(&policy) {
                tracing::warn!(detail = %rb.detail, "read-back mismatch, re-applying");
                rb = win.backend.apply(&policy)?;
                if !rb.matches(&policy) {
                    return Err(unavailable(format!("read-back mismatch: {}", rb.detail)));
                }
            }
            Ok(rb)
        })();
        if r.is_err() && policy.is_stealth() && !policy.capture_excluded {
            let mut safe = policy;
            safe.capture_excluded = true;
            *win.policy.lock() = safe;
            let _ = win.backend.apply(&safe);
            win.backend.hide();
            win.visible.store(false, Ordering::SeqCst);
            tracing::error!("capture-visible state not confirmed: fell back to excluded and hid the window");
        }
        r
    }

    fn show_core(&self, label: &str, win: &Win) -> Result<()> {
        let policy = *win.policy.lock();
        let r = (|| {
            self.apply_core(win)?;
            win.backend.show(&policy)?;
            self.apply_core(win).inspect_err(|_| win.backend.hide())
        })();
        let ok = r.is_ok();
        if !ok {
            win.backend.hide();
        }
        win.visible.store(ok, Ordering::SeqCst);
        self.record(label, &r);
        r.map(|_| ())
    }

    fn reassert_core(&self, label: &str, win: &Win) {
        let policy = *win.policy.lock();
        let drift = !win.backend.verify(&policy).matches(&policy);
        if policy.is_stealth() && win.visible.load(Ordering::SeqCst) && win.backend.rejoin_desktops() {
            tracing::warn!(label, "window was missing on the current desktop, put back");
        }
        let r = self.apply_core(win);
        if drift {
            tracing::warn!(label, "stealth flag drifted, re-applied");
        }
        if r.is_err() && policy.is_stealth() {
            win.backend.hide();
            win.visible.store(false, Ordering::SeqCst);
        }
        self.record(label, &r);
        if r.is_err() && !policy.is_stealth() && policy.capture_excluded {
            let then = self.inner.unshielded.lock().clone();
            if let Some(then) = then {
                then();
            }
        }
    }

    fn record(&self, label: &str, r: &Result<Readback>) {
        let st = match r {
            Ok(_) => StealthStatus::Verified,
            Err(e) => StealthStatus::Unavailable(e.detail.clone().unwrap_or_else(|| e.code.to_string())),
        };
        self.inner.status.lock().insert(label.to_string(), st);
        let agg = self.status();
        let mut last = self.inner.notifier.last.lock();
        if last.as_ref() != Some(&agg) {
            *last = Some(agg.clone());
            if let Some(s) = self.inner.notifier.sink.lock().clone() {
                s.emit(AppEvent::Stealth(agg));
            }
        }
    }
}

fn verify_core(win: &Win) -> StealthStatus {
    let policy = *win.policy.lock();
    let rb = win.backend.verify(&policy);
    if rb.matches(&policy) {
        StealthStatus::Verified
    } else {
        StealthStatus::Degraded(format!("flag drifted: {}", rb.detail))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::fake::FakeBackend;
    use lowk_types::fakes::InlineMainThread;
    use lowk_types::test_support::CollectEventSink;

    fn guard() -> (StealthGuard, FakeBackend, FakeBackend) {
        let g = StealthGuard::new(Arc::new(InlineMainThread));
        let (o, m) = (FakeBackend::new(), FakeBackend::new());
        g.protect_backend("overlay", WindowPolicy::OVERLAY, Arc::new(o.clone()))
            .unwrap();
        g.protect_backend("main", WindowPolicy::main(false), Arc::new(m.clone()))
            .unwrap();
        (g, o, m)
    }

    #[test]
    fn flags_applied_before_first_show_and_independent() {
        let (g, o, m) = guard();
        assert!(o.0.lock().excluded);
        assert!(!m.0.lock().excluded);
        g.show("overlay").unwrap();
        let calls = o.calls();
        let show = calls.iter().position(|c| c == "show").unwrap();
        let first_apply = calls.iter().position(|c| c == "apply").unwrap();
        assert!(first_apply < show, "apply must precede show: {calls:?}");
        assert_eq!(g.verify("overlay"), StealthStatus::Verified);
        g.set_policy("main", WindowPolicy::main(true)).unwrap();
        assert!(m.0.lock().excluded && o.0.lock().excluded);
        g.set_policy("main", WindowPolicy::main(false)).unwrap();
        assert!(!m.0.lock().excluded && o.0.lock().excluded);
    }

    #[test]
    fn fails_closed_when_os_ignores_flag() {
        let g = StealthGuard::new(Arc::new(InlineMainThread));
        let o = FakeBackend::new();
        o.0.lock().refuse_flag = true;
        let r = g.protect_backend("overlay", WindowPolicy::OVERLAY, Arc::new(o.clone()));
        assert_eq!(r.unwrap_err().code, ErrorCode::StealthUnavailable);
        assert!(matches!(g.status(), StealthStatus::Unavailable(_)));
        let r = g.show("overlay");
        assert_eq!(r.unwrap_err().code, ErrorCode::StealthUnavailable);
        assert!(!o.0.lock().visible, "must never be visible");
    }

    #[test]
    fn a_main_window_that_cannot_be_hidden_is_not_reported_as_a_lost_overlay() {
        let (g, _o, m) = guard();
        m.0.lock().refuse_flag = true;
        assert!(g.set_policy("main", WindowPolicy::main(true)).is_err());
        assert_eq!(g.status(), StealthStatus::Verified);
    }

    #[test]
    fn a_main_window_that_loses_its_protection_later_is_reported() {
        let (g, o, m) = guard();
        let told = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = told.clone();
        g.on_unshielded(Arc::new(move || {
            count.fetch_add(1, Ordering::SeqCst);
        }));
        g.set_policy("main", WindowPolicy::main(true)).unwrap();
        g.on_policy_change();
        o.0.lock().refuse_flag = true;
        o.0.lock().excluded = false;
        g.on_policy_change();
        assert_eq!(told.load(Ordering::SeqCst), 0, "the overlay hides itself");
        m.0.lock().refuse_flag = true;
        m.0.lock().excluded = false;
        g.on_policy_change();
        assert_eq!(told.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn the_watchdog_notices_a_main_window_that_lost_its_protection_without_an_event() {
        let (g, _o, m) = guard();
        let told = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = told.clone();
        g.on_unshielded(Arc::new(move || {
            count.fetch_add(1, Ordering::SeqCst);
        }));
        g.set_policy("main", WindowPolicy::main(true)).unwrap();
        let reset = |refuse| {
            let mut s = m.0.lock();
            s.refuse_flag = refuse;
            s.excluded = false;
            s.calls.clear();
        };
        m.0.lock().visible = true;
        reset(false);
        g.watchdog_tick();
        assert!(m.0.lock().excluded, "put back");
        assert_eq!(told.load(Ordering::SeqCst), 0);
        m.0.lock().calls.clear();
        g.watchdog_tick();
        assert!(
            !m.calls().contains(&"apply".into()),
            "a protected window is only read"
        );

        reset(true);
        g.watchdog_tick();
        assert_eq!(told.load(Ordering::SeqCst), 1);

        m.0.lock().visible = false;
        reset(true);
        g.watchdog_tick();
        assert_eq!(told.load(Ordering::SeqCst), 1, "closed from view: silent");
        assert!(!m.calls().contains(&"apply".into()));

        m.0.lock().visible = true;
        g.set_policy("main", WindowPolicy::main(false)).unwrap();
        m.0.lock().calls.clear();
        g.watchdog_tick();
        assert!(m.calls().is_empty(), "the switch is off: {:?}", m.calls());
    }

    #[test]
    fn show_reset_by_os_is_caught_post_show() {
        let g = StealthGuard::new(Arc::new(InlineMainThread));
        let o = FakeBackend::new();
        g.protect_backend("overlay", WindowPolicy::OVERLAY, Arc::new(o.clone()))
            .unwrap();
        o.0.lock().reset_on_show = true;
        g.show("overlay").unwrap();
        assert!(o.0.lock().excluded, "re-applied after show");
        assert!(o.0.lock().visible);
    }

    #[test]
    fn watchdog_repairs_drift_and_hides_on_unrecoverable() {
        let (g, o, _m) = guard();
        g.show("overlay").unwrap();
        o.0.lock().excluded = false;
        assert!(matches!(g.verify("overlay"), StealthStatus::Degraded(_)));
        g.watchdog_tick();
        assert!(o.0.lock().excluded);
        assert!(o.0.lock().visible);
        {
            let mut s = o.0.lock();
            s.excluded = false;
            s.refuse_flag = true;
        }
        g.watchdog_tick();
        assert!(!o.0.lock().visible);
        assert!(matches!(g.status(), StealthStatus::Unavailable(_)));
    }

    #[test]
    fn panic_hides_blocks_show_and_restores() {
        let (g, o, m) = guard();
        g.show("overlay").unwrap();
        g.show("main").unwrap();
        g.set_panic(true);
        g.set_panic(true);
        assert!(g.panic_active(), "asking twice does not release it");
        assert!(!o.0.lock().visible);
        assert!(m.0.lock().visible, "panic does not touch main");
        g.show("overlay").unwrap();
        assert!(!o.0.lock().visible, "re-show blocked");
        g.set_panic(false);
        g.set_panic(false);
        assert!(o.0.lock().visible, "restored via apply->verify->show");
        assert!(!g.panic_active());
    }

    fn visible_guard() -> (StealthGuard, FakeBackend) {
        let g = StealthGuard::new(Arc::new(InlineMainThread));
        let o = FakeBackend::new();
        g.protect_backend("overlay", WindowPolicy::overlay(true), Arc::new(o.clone()))
            .unwrap();
        (g, o)
    }

    #[test]
    fn capture_visible_is_the_desired_state_and_is_never_re_excluded() {
        let (g, o) = visible_guard();
        assert!(!o.0.lock().excluded, "visible from the first apply");
        g.show("overlay").unwrap();
        assert!(o.0.lock().visible && !o.0.lock().excluded);
        for _ in 0..3 {
            g.watchdog_tick();
        }
        g.on_policy_change();
        assert!(
            !o.0.lock().excluded,
            "the guard must not re-apply exclusion while visible"
        );
        assert_eq!(g.verify("overlay"), StealthStatus::Verified);
        assert!(o.0.lock().visible, "still shown");
        assert!(matches!(g.status(), StealthStatus::Degraded(_)));
    }

    #[test]
    fn invisible_re_applies_exclusion_on_every_pass() {
        let (g, o, _m) = guard();
        g.show("overlay").unwrap();
        o.0.lock().excluded = false;
        g.watchdog_tick();
        assert!(o.0.lock().excluded);
        o.0.lock().excluded = false;
        g.on_policy_change();
        assert!(o.0.lock().excluded);
        assert_eq!(g.status(), StealthStatus::Verified);
    }

    #[test]
    fn toggling_both_ways_takes_effect_at_once_without_a_re_show() {
        let (g, o, _m) = guard();
        g.show("overlay").unwrap();
        assert!(o.0.lock().excluded);
        let shows = o.calls().iter().filter(|c| *c == "show").count();
        g.set_policy("overlay", WindowPolicy::overlay(true)).unwrap();
        assert!(!o.0.lock().excluded && o.0.lock().visible);
        assert_eq!(g.capture_excluded("overlay"), Some(false));
        g.watchdog_tick();
        assert!(!o.0.lock().excluded, "watchdog keeps the new desired state");
        g.set_policy("overlay", WindowPolicy::overlay(false)).unwrap();
        assert!(o.0.lock().excluded && o.0.lock().visible, "re-applied at once");
        assert_eq!(g.capture_excluded("overlay"), Some(true));
        assert_eq!(
            o.calls().iter().filter(|c| *c == "show").count(),
            shows,
            "no hide/show flicker"
        );
        assert_eq!(g.status(), StealthStatus::Verified);
    }

    #[test]
    fn switching_back_fails_closed_when_the_os_refuses() {
        let (g, o) = visible_guard();
        g.show("overlay").unwrap();
        o.0.lock().refuse_flag = true;
        assert!(g.set_policy("overlay", WindowPolicy::overlay(false)).is_err());
        assert!(!o.0.lock().visible, "never visible and unexcluded");
    }

    #[test]
    fn panic_hide_still_hides_a_capture_visible_overlay() {
        let (g, o) = visible_guard();
        g.show("overlay").unwrap();
        g.set_panic(true);
        assert!(!o.0.lock().visible);
        g.show("overlay").unwrap();
        assert!(!o.0.lock().visible, "re-show blocked");
    }

    #[test]
    fn failed_visible_apply_falls_back_to_exclusion_and_hides() {
        let (g, o) = visible_guard();
        g.show("overlay").unwrap();
        o.0.lock().refuse_flag = true;
        o.0.lock().excluded = true;
        assert!(g.set_policy("overlay", WindowPolicy::overlay(true)).is_err());
        assert_eq!(
            g.capture_excluded("overlay"),
            Some(true),
            "desired state fell back to hidden"
        );
        assert!(!o.0.lock().visible, "window hidden");
        assert!(o.0.lock().excluded, "exclusion re-applied/kept");
    }

    #[test]
    fn status_events_deduplicated() {
        let (g, _o, _m) = guard();
        let sink = Arc::new(CollectEventSink::default());
        g.set_sink(sink.clone());
        g.show("overlay").unwrap();
        g.apply("overlay").unwrap();
        let n = sink.0.lock().unwrap().len();
        assert!(n <= 1, "{n}");
    }

    #[test]
    fn unknown_label_is_error() {
        let (g, ..) = guard();
        assert!(g.show("nope").is_err());
        assert!(matches!(g.verify("nope"), StealthStatus::Unavailable(_)));
    }
}
