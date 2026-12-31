use crate::matcher::{Fire, Matcher, Raw};
use crate::typing::{typed, Typed};
use lowk_types::{now_mono_ns, BindEvent, BindSpec, Mods};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::{Duration, Instant};

#[derive(Default)]
struct Inner {
    matcher: Matcher,
    mods: Mods,
    typist: Option<Sender<Typed>>,
}

pub struct Engine {
    core: Arc<Core>,
    timer: Mutex<Option<std::thread::JoinHandle<()>>>,
}

struct Core {
    inner: Mutex<Inner>,
    wake: Condvar,
    tx: Sender<BindEvent>,
    shutdown: std::sync::atomic::AtomicBool,
}

impl Engine {
    pub fn new(tx: Sender<BindEvent>) -> Self {
        Self {
            core: Arc::new(Core {
                inner: Mutex::new(Inner::default()),
                wake: Condvar::new(),
                tx,
                shutdown: std::sync::atomic::AtomicBool::new(false),
            }),
            timer: Mutex::new(None),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.core.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn emit(&self, evs: impl IntoIterator<Item = Fire>) {
        for f in evs {
            tracing::debug!(action = ?f.action, phase = ?f.phase, "input: matched, queued for dispatch");
            let _ = self.core.tx.send(BindEvent {
                action: f.action,
                phase: f.phase,
                t_mono_ns: now_mono_ns(),
                template: f.template,
            });
        }
    }

    pub fn set_binds(&self, binds: Vec<BindSpec>) {
        let evs = self.lock().matcher.set_binds(binds);
        self.core.wake.notify_one();
        self.emit(evs);
    }

    pub fn set_hold_delay(&self, delay: Duration) {
        let mut guard = self.lock();
        let out = guard.matcher.set_hold_delay(delay);
        mask_alt_hold(&out);
        drop(guard);
        self.emit(out.events);
        self.core.wake.notify_one();
    }

    fn ensure_timer(&self) {
        if self.lock().matcher.next_deadline().is_none() {
            return;
        }
        let mut timer = self.timer.lock().unwrap_or_else(|e| e.into_inner());
        if timer.is_some() {
            self.core.wake.notify_one();
            return;
        }
        let weak = Arc::downgrade(&self.core);
        *timer = Some(
            std::thread::Builder::new()
                .name("lowk-input-hold-timer".into())
                .spawn(move || timer_loop(weak))
                .expect("spawn input hold timer"),
        );
    }

    pub fn watch_typing(&self, tx: Option<Sender<Typed>>) {
        self.lock().typist = tx;
    }

    pub fn click(&self) {
        if let Some(tx) = &self.lock().typist {
            let _ = tx.send(Typed::Click);
        }
    }

    pub fn lost(&self) {
        if let Some(tx) = self.lock().typist.take() {
            let _ = tx.send(Typed::Lost);
        }
    }

    pub fn held(&self) -> (Vec<&'static str>, u32) {
        let g = self.lock();
        (g.matcher.held_keys(), g.matcher.mouse_held())
    }

    pub fn release_stale(&self, keys: &[&'static str], mouse: bool) {
        for &code in keys {
            self.on_raw(Raw::Key {
                code,
                down: false,
                repeat: false,
            });
        }
        if mouse {
            let evs = self.lock().matcher.release_stale_mouse();
            self.emit(evs);
        }
    }

    pub fn baseline_mods(&self, m: Mods) {
        let mut g = self.lock();
        g.mods = m;
        g.matcher.set_baseline_mods(m);
        drop(g);
        self.core.wake.notify_one();
    }

    pub fn on_raw(&self, raw: Raw) -> bool {
        self.on_key(raw, || None)
    }

    pub fn on_key(&self, raw: Raw, text: impl FnOnce() -> Option<char>) -> bool {
        let mut guard = self.lock();
        let g = &mut *guard;
        match raw {
            Raw::Mods(m) => g.mods = m,
            Raw::Reset => g.mods = Mods::NONE,
            _ => {}
        }
        let out = g.matcher.handle(raw);
        if let (Some(tx), true) = (&g.typist, out.events.is_empty()) {
            if let Some(t) = typed(raw, g.mods, text) {
                let _ = tx.send(t);
            }
        }
        mask_alt_hold(&out);
        drop(guard);
        self.core.wake.notify_one();
        self.ensure_timer();
        if out.events.is_empty()
            && matches!(
                raw,
                Raw::Key {
                    down: true,
                    repeat: false,
                    ..
                }
            )
        {
            tracing::debug!("input: key down reached the matcher, no bind matched");
        }
        self.emit(out.events);
        out.swallow
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        {
            let _guard = self.core.inner.lock().unwrap_or_else(|e| e.into_inner());
            self.core
                .shutdown
                .store(true, std::sync::atomic::Ordering::Release);
        }
        self.core.wake.notify_all();
        if let Some(timer) = self.timer.get_mut().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = timer.join();
        }
    }
}

fn timer_loop(weak: Weak<Core>) {
    loop {
        let Some(core) = weak.upgrade() else { return };
        if core.shutdown.load(std::sync::atomic::Ordering::Acquire) {
            return;
        }
        let mut guard = core.inner.lock().unwrap_or_else(|e| e.into_inner());
        if core.shutdown.load(std::sync::atomic::Ordering::Acquire) {
            return;
        }
        let Some(deadline) = guard.matcher.next_deadline() else {
            let g = core.wake.wait(guard).unwrap_or_else(|e| e.into_inner());
            drop(g);
            continue;
        };
        let now = Instant::now();
        if now < deadline {
            let (g, _) = core
                .wake
                .wait_timeout(guard, deadline - now)
                .unwrap_or_else(|e| e.into_inner());
            drop(g);
            continue;
        }
        let out = guard.matcher.poll(now);
        mask_alt_hold(&out);
        drop(guard);
        for f in out.events {
            tracing::debug!(action = ?f.action, phase = ?f.phase, "input: matched, queued for dispatch");
            let _ = core.tx.send(BindEvent {
                action: f.action,
                phase: f.phase,
                t_mono_ns: now_mono_ns(),
                template: f.template,
            });
        }
    }
}

fn mask_alt_hold(out: &crate::matcher::Outcome) {
    #[cfg(windows)]
    if out.mask_alt {
        crate::platform::win::mask_alt_hold();
    }
    #[cfg(not(windows))]
    let _ = out;
}

#[cfg(test)]
mod tests {
    use super::*;
    use lowk_types::{ActionId, KeyCode, MouseBtn, Phase, Trigger};
    use std::sync::mpsc::{channel, Receiver};

    fn engine() -> (Engine, Receiver<BindEvent>) {
        let (tx, rx) = channel();
        (Engine::new(tx), rx)
    }

    #[test]
    fn events_flow_and_stamp() {
        let (e, rx) = engine();
        e.set_binds(vec![BindSpec {
            action: ActionId::MoveHold,
            trigger: Trigger::ModifierOnly { mods: Mods::ALT },
            swallow: false,
            template: None,
        }]);
        e.on_raw(Raw::Mods(Mods::ALT));
        e.on_raw(Raw::Mods(Mods::NONE));
        let a = rx.try_recv().unwrap();
        let b = rx.try_recv().unwrap();
        assert_eq!((a.phase, b.phase), (Phase::Down, Phase::Up));
        assert!(b.t_mono_ns >= a.t_mono_ns);
    }

    #[test]
    fn typing_is_seen_only_while_watched_and_never_as_a_hotkey() {
        let (e, _rx) = engine();
        e.set_binds(vec![BindSpec {
            action: ActionId::Ask,
            trigger: Trigger::Combo {
                mods: Mods::NONE,
                key: KeyCode::new("KeyJ"),
            },
            swallow: false,
            template: None,
        }]);
        let press = |code: &'static str| {
            for down in [true, false] {
                let key = Raw::Key {
                    code,
                    down,
                    repeat: false,
                };
                e.on_key(key, || code.chars().last().map(|c| c.to_ascii_lowercase()));
            }
        };
        press("KeyA");
        let (tx, typed) = channel();
        e.watch_typing(Some(tx));
        press("KeyB");
        press("KeyJ");
        e.watch_typing(None);
        press("KeyC");
        assert_eq!(typed.iter().collect::<Vec<_>>(), [Typed::Char('b')]);
    }

    #[test]
    fn a_dead_listener_ends_the_typing_channel_with_a_notice() {
        let (e, _rx) = engine();
        let (tx, typed) = channel();
        e.watch_typing(Some(tx));
        e.lost();
        e.lost();
        assert_eq!(typed.try_recv(), Ok(Typed::Lost));
        assert_eq!(typed.try_recv(), Err(std::sync::mpsc::TryRecvError::Disconnected));
    }

    #[test]
    fn timer_fires_without_more_input_and_drop_joins_worker() {
        let (e, rx) = engine();
        e.set_hold_delay(Duration::from_millis(50));
        e.set_binds(vec![BindSpec {
            action: ActionId::ClickHold,
            trigger: Trigger::ModifierOnly { mods: Mods::CTRL },
            swallow: false,
            template: None,
        }]);
        e.on_raw(Raw::Mods(Mods::CTRL));
        let down = rx
            .recv_timeout(Duration::from_secs(1))
            .expect("timer should fire pending hold");
        assert_eq!((down.action, down.phase), (ActionId::ClickHold, Phase::Down));
        let started = Instant::now();
        drop(e);
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "timer thread did not stop promptly"
        );
    }

    #[test]
    fn releasing_a_key_whose_up_was_lost_revives_modifier_only_binds() {
        let (e, rx) = engine();
        e.set_binds(vec![BindSpec {
            action: ActionId::ClickHold,
            trigger: Trigger::ModifierOnly { mods: Mods::CTRL },
            swallow: false,
            template: None,
        }]);
        e.on_raw(Raw::Key {
            code: "Tab",
            down: true,
            repeat: false,
        });
        e.on_raw(Raw::Mods(Mods::CTRL));
        e.on_raw(Raw::Mods(Mods::NONE));
        assert!(rx.try_recv().is_err(), "silenced by the phantom key");
        assert_eq!(e.held(), (vec!["Tab"], 0));
        e.release_stale(&["Tab"], false);
        assert_eq!(e.held(), (vec![], 0));
        e.on_raw(Raw::Mods(Mods::CTRL));
        e.on_raw(Raw::Mods(Mods::NONE));
        assert_eq!(rx.try_recv().unwrap().phase, Phase::Down);
        assert_eq!(rx.try_recv().unwrap().phase, Phase::Up);
    }

    #[test]
    fn releasing_a_lost_mouse_up_ends_the_hold_it_started() {
        let (e, rx) = engine();
        e.set_binds(vec![BindSpec {
            action: ActionId::Ask,
            trigger: Trigger::Mouse {
                button: MouseBtn::Forward,
                mods: Mods::NONE,
            },
            swallow: false,
            template: None,
        }]);
        e.on_raw(Raw::Mouse {
            button: MouseBtn::Forward,
            down: true,
        });
        assert_eq!(rx.try_recv().unwrap().phase, Phase::Down);
        assert_eq!(e.held().1, 1);
        e.release_stale(&[], true);
        assert_eq!(e.held().1, 0);
        assert_eq!(rx.try_recv().unwrap().phase, Phase::Up);
    }
}
