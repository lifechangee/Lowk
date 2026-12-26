use crate::backend::WindowBackend;
use crate::guard::{run_main_sync, StealthGuard};
use crate::magnet::Magnet;
use crate::mode::{Interaction, ModeInput, ModeMachine};
use lowk_types::*;
use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const OVERLAY: &str = "overlay";
pub const MAIN: &str = "main";
pub const PILL: &str = "pill";
pub const AREA: &str = "area";
pub const STUCK: &str = "stuck";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowEventKind {
    Focused(bool),
    Moved,
    Resized,
    ScaleFactorChanged,
    ThemeChanged,
    DisplayChanged,
    SpaceChanged,
    Wake,
}

const MOVE_THRESHOLD: f64 = 4.0;

struct Follow {
    stop: Arc<AtomicBool>,
    handle: std::thread::JoinHandle<()>,
}

impl Follow {
    fn start(
        name: &str,
        main: Arc<dyn MainThread>,
        backend: Arc<dyn WindowBackend>,
        magnet: Magnet,
        from: (f64, f64),
        cursor: Arc<dyn CursorSource>,
    ) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let stop2 = stop.clone();
        let latest = Arc::new(Mutex::new(from));
        let pending = Arc::new(AtomicBool::new(false));
        let handle = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                let mut moved = false;
                while !stop2.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(8));
                    let at = cursor.position();
                    moved = moved || (at.0 - from.0).hypot(at.1 - from.1) >= MOVE_THRESHOLD;
                    if !moved {
                        continue;
                    }
                    *latest.lock() = at;
                    if pending.swap(true, Ordering::SeqCst) {
                        continue;
                    }
                    let (latest, pending, backend) = (latest.clone(), pending.clone(), backend.clone());
                    main.run(Box::new(move || {
                        pending.store(false, Ordering::SeqCst);
                        let c = *latest.lock();
                        let (x, y) = magnet.target(c, &backend.display_frames());
                        backend.set_origin(x, y);
                    }));
                }
            })
            .expect("spawn magnet");
        Self { stop, handle }
    }

    fn end(self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = self.handle.join();
    }
}

pub struct OverlayCtl {
    pub(crate) guard: StealthGuard,
    main: Arc<dyn MainThread>,
    backend: Arc<dyn WindowBackend>,
    main_backend: Mutex<Option<Arc<dyn WindowBackend>>>,
    machine: Arc<Mutex<ModeMachine>>,
    applied: Arc<Mutex<Interaction>>,
    sink: Mutex<Option<Arc<dyn EventSink>>>,
    follow: Mutex<Option<Follow>>,
    last_reassert: Mutex<Instant>,
    pub(crate) resample: AtomicBool,
    capture: Mutex<Option<Arc<dyn ScreenGrab>>>,
    hidden: Mutex<Option<Box<dyn Fn() + Send>>>,
    displays: Mutex<Option<Box<dyn Fn() + Send>>>,
}

fn place_inside(b: &dyn WindowBackend, x: f64, y: f64) {
    let f = b.frame();
    let c = (x + f.w / 2.0, y + f.h / 2.0);
    let (x, y) = crate::magnet::clamp_origin((x, y), (f.w, f.h), c, &b.display_frames());
    b.set_origin(x, y);
}

impl OverlayCtl {
    pub fn new(guard: StealthGuard, main: Arc<dyn MainThread>, backend: Arc<dyn WindowBackend>) -> Arc<Self> {
        Arc::new(Self {
            guard,
            main,
            backend,
            main_backend: Mutex::new(None),
            machine: Arc::new(Mutex::new(ModeMachine::new())),
            applied: Arc::new(Mutex::new(Interaction::Passive)),
            sink: Mutex::new(None),
            follow: Mutex::new(None),
            last_reassert: Mutex::new(Instant::now()),
            resample: AtomicBool::new(false),
            capture: Mutex::new(None),
            hidden: Mutex::new(None),
            displays: Mutex::new(None),
        })
    }

    pub(crate) fn set_sink(&self, s: Arc<dyn EventSink>) {
        *self.sink.lock() = Some(s);
    }
    pub(crate) fn set_main_backend(&self, b: Option<Arc<dyn WindowBackend>>) {
        *self.main_backend.lock() = b;
    }
    pub fn set_selftest_capture(&self, c: Arc<dyn ScreenGrab>) {
        *self.capture.lock() = Some(c);
    }

    pub fn on_hidden(&self, then: Box<dyn Fn() + Send>) {
        *self.hidden.lock() = Some(then);
    }

    pub fn on_displays_changed(&self, then: Box<dyn Fn() + Send>) {
        *self.displays.lock() = Some(then);
    }

    pub(crate) fn displays_changed(&self) {
        if let Some(then) = &*self.displays.lock() {
            then();
        }
    }

    fn ended(&self) {
        let _ = self.input(ModeInput::Hidden);
        if let Some(then) = &*self.hidden.lock() {
            then();
        }
    }

    pub fn frame(&self) -> Rect {
        let b = self.backend.clone();
        run_main_sync(&self.main, move || b.frame())
    }

    pub fn set_origin(&self, x: f64, y: f64) {
        let b = self.backend.clone();
        run_main_sync(&self.main, move || place_inside(&*b, x, y));
        self.resample.store(true, Ordering::SeqCst);
    }

    pub fn set_frame(&self, panel: Rect, window: Rect, clip: bool) {
        let b = self.backend.clone();
        run_main_sync(&self.main, move || b.set_frame(panel, window, clip));
        self.resample.store(true, Ordering::SeqCst);
    }

    pub fn display_frames(&self) -> Vec<Rect> {
        let b = self.backend.clone();
        run_main_sync(&self.main, move || b.display_frames())
    }

    fn emit_mode(&self, m: OverlayMode) {
        if let Some(s) = self.sink.lock().clone() {
            s.emit(AppEvent::Overlay(OverlayEvent::Mode(m)));
        }
    }

    fn sync_style(&self) -> Result<()> {
        let (b, machine, applied) = (self.backend.clone(), self.machine.clone(), self.applied.clone());
        let guard = self.guard.clone();
        run_main_sync(&self.main, move || {
            let want = machine.lock().style();
            let mut cur = applied.lock();
            if want != *cur {
                if want == Interaction::Interactive && !guard.is_visible(OVERLAY) {
                    machine.lock().force_style(*cur);
                    return Err(AppError::new(ErrorCode::StealthUnavailable)
                        .with_detail("the overlay is not on screen"));
                }
                if let Err(e) = b.set_interaction(want) {
                    machine.lock().force_style(*cur);
                    return Err(e);
                }
                *cur = want;
            }
            Ok(())
        })
    }

    fn input(&self, i: ModeInput) -> Result<()> {
        let change = self.machine.lock().apply(i);
        let Some(c) = change else { return Ok(()) };
        if c.prev != c.now && (c.prev == OverlayMode::Interactive || c.now == OverlayMode::Interactive) {
            tracing::info!(prev = ?c.prev, now = ?c.now, cause = ?i, "overlay mode");
        }
        if c.style_changed {
            self.sync_style()?;
            if self.guard.is_visible(OVERLAY) && self.guard.verify(OVERLAY) != StealthStatus::Verified {
                let _ = self.guard.apply(OVERLAY);
            }
        }
        if c.prev != c.now {
            self.emit_mode(c.now);
        }
        Ok(())
    }

    pub fn hover(&self, phase: Phase) {
        tracing::info!(
            ?phase,
            overlay_visible = self.guard.is_visible(OVERLAY),
            "overlay hover hold"
        );
        let _ = self.input(match phase {
            Phase::Down => ModeInput::HoverDown,
            Phase::Up => ModeInput::HoverUp,
        });
    }

    pub fn ignores_mouse(&self) -> Option<bool> {
        let b = self.backend.clone();
        run_main_sync(&self.main, move || b.ignores_mouse())
    }

    pub fn escape(&self) {
        let _ = self.input(ModeInput::Escape);
    }

    pub fn on_window_event(&self, ev: WindowEventKind) {
        if ev == WindowEventKind::Focused(false) && self.machine.lock().style() == Interaction::Interactive {
            tracing::info!("overlay lost focus while interactive; staying interactive");
        }
        if matches!(
            ev,
            WindowEventKind::Moved
                | WindowEventKind::Resized
                | WindowEventKind::DisplayChanged
                | WindowEventKind::ScaleFactorChanged
        ) {
            self.resample.store(true, Ordering::SeqCst);
        }
        if self.machine.lock().is_moving() {
            return;
        }
        let mut last = self.last_reassert.lock();
        if last.elapsed() >= Duration::from_millis(100) {
            *last = Instant::now();
            drop(last);
            self.guard.on_policy_change();
        }
    }

    pub fn move_hold_with(&self, phase: Phase, cursor: Arc<dyn CursorSource>) {
        match phase {
            Phase::Down => {
                if self.follow.lock().is_some() || !self.guard.is_visible(OVERLAY) {
                    return;
                }
                let frame = self.frame();
                let from = cursor.position();
                let magnet = Magnet::begin((frame.x, frame.y), (frame.w, frame.h), from);
                let _ = self.input(ModeInput::MoveDown);
                let follow = Follow::start(
                    "lowk-magnet",
                    self.main.clone(),
                    self.backend.clone(),
                    magnet,
                    from,
                    cursor,
                );
                *self.follow.lock() = Some(follow);
            }
            Phase::Up => {
                let f = self.follow.lock().take();
                if let Some(f) = f {
                    f.end();
                }
                let _ = self.input(ModeInput::MoveUp);
                let _ = self.guard.apply(OVERLAY);
                self.resample.store(true, Ordering::SeqCst);
            }
        }
    }

    fn count_color(rgba: &[u8], pred: impl Fn(u8, u8, u8) -> bool) -> usize {
        rgba.chunks_exact(4).filter(|p| pred(p[0], p[1], p[2])).count()
    }
}

impl OverlayController for OverlayCtl {
    fn show(&self) -> Result<()> {
        if self.guard.is_visible(OVERLAY) {
            return Ok(());
        }
        self.input(ModeInput::Hidden)?;
        self.guard.show(OVERLAY)
    }

    fn hide(&self) {
        if let Some(f) = self.follow.lock().take() {
            f.end();
            let _ = self.input(ModeInput::MoveUp);
        }
        self.guard.hide(OVERLAY);
        self.ended();
    }

    fn set_mode(&self, m: OverlayMode) -> Result<()> {
        if m == OverlayMode::Moving {
            return self.input(ModeInput::MoveDown);
        }
        if m == OverlayMode::Hover {
            return self.input(ModeInput::HoverDown);
        }
        self.input(ModeInput::Set(m))
    }

    fn mode(&self) -> OverlayMode {
        self.machine.lock().effective()
    }

    fn move_hold(&self, phase: Phase, cursor: Arc<dyn CursorSource>) {
        self.move_hold_with(phase, cursor);
    }

    fn status(&self) -> StealthStatus {
        self.guard.status()
    }

    fn selftest(&self) -> Result<SelfTestReport> {
        let mut details = String::new();
        let ov = self.guard.verify(OVERLAY);
        let mut overlay_hidden = ov == StealthStatus::Verified;
        details.push_str(&format!("overlay flag: {ov:?}; "));
        if self.guard.capture_excluded(OVERLAY) == Some(false) {
            overlay_hidden = false;
            details.push_str("overlay is set visible to capture (user setting); ");
        }
        let mut main_visible = false;
        if let Some(mb) = self.main_backend.lock().clone() {
            main_visible = run_main_sync(&self.main, move || mb.is_visible());
            details.push_str(&format!("main window visible: {main_visible}; "));
        } else {
            details.push_str("main window not registered; ");
        }
        let mut pixels_checked = false;
        let cap = self.capture.lock().clone();
        if let Some(cap) = cap {
            if self.guard.is_visible(OVERLAY) {
                let f = self.frame();
                match cap.grab(f) {
                    Ok((px, ..)) => {
                        pixels_checked = true;
                        let n = Self::count_color(&px, |r, g, b| r > 170 && b > 170 && g < 100);
                        details.push_str(&format!("pixels: overlay sentinel px={n}; "));
                        if n > 500 {
                            overlay_hidden = false;
                        }
                    }
                    Err(e) => details.push_str(&format!("pixel layer unavailable ({e}); ")),
                }
            } else {
                details.push_str("pixel layer skipped (overlay hidden); ");
            }
        } else {
            details.push_str("pixel layer not configured; ");
        }
        Ok(SelfTestReport {
            overlay_hidden,
            pixels_checked,
            main_visible,
            details,
        })
    }
}

pub fn pill_origin(edge: PillEdge, size: (f64, f64), display: Rect) -> (f64, f64) {
    match edge {
        PillEdge::Left => (display.x, display.y + (display.h - size.1) / 2.0),
        PillEdge::Right => (
            display.x + display.w - size.0,
            display.y + (display.h - size.1) / 2.0,
        ),
        PillEdge::Top => (display.x + (display.w - size.0) / 2.0, display.y),
        PillEdge::Bottom => (
            display.x + (display.w - size.0) / 2.0,
            display.y + display.h - size.1,
        ),
    }
}

pub struct PillCtl {
    guard: StealthGuard,
    main: Arc<dyn MainThread>,
    backend: Arc<dyn WindowBackend>,
    follow: Mutex<Option<Follow>>,
    drag: Mutex<Option<Magnet>>,
}

impl PillCtl {
    pub(crate) fn new(
        guard: StealthGuard,
        main: Arc<dyn MainThread>,
        backend: Arc<dyn WindowBackend>,
    ) -> Self {
        Self {
            guard,
            main,
            backend,
            follow: Mutex::new(None),
            drag: Mutex::new(None),
        }
    }
    pub fn show(&self, edge: PillEdge) -> Result<()> {
        self.show_with(edge, |_| None)
    }
    pub fn show_with(
        &self,
        edge: PillEdge,
        lookup: impl Fn(&Rect) -> Option<(f64, f64)> + Send + 'static,
    ) -> Result<()> {
        let b = self.backend.clone();
        run_main_sync(&self.main, move || {
            let f = b.frame();
            let displays = b.display_frames();
            let here = crate::magnet::display_for((f.x + f.w / 2.0, f.y + f.h / 2.0), &displays);
            let saved = here
                .iter()
                .chain(&displays)
                .find_map(|d| lookup(d).map(|p| (p, *d)));
            let at = match saved {
                Some((p, d)) => Some(crate::magnet::clamp_origin(p, (f.w, f.h), p, &[d])),
                None => here.map(|d| pill_origin(edge, (f.w, f.h), d)),
            };
            if let Some((x, y)) = at {
                b.set_origin(x, y);
            }
        });
        self.guard.show(PILL)?;
        let b = self.backend.clone();
        run_main_sync(&self.main, move || b.set_interaction(Interaction::Hover))
    }
    pub fn hide(&self) {
        self.stop_follow();
        let b = self.backend.clone();
        run_main_sync(&self.main, move || {
            let _ = b.set_interaction(Interaction::Passive);
        });
        self.guard.hide(PILL)
    }
    pub fn is_visible(&self) -> bool {
        self.guard.is_visible(PILL)
    }
    pub fn frame(&self) -> Rect {
        let b = self.backend.clone();
        run_main_sync(&self.main, move || b.frame())
    }
    pub fn display_frames(&self) -> Vec<Rect> {
        let b = self.backend.clone();
        run_main_sync(&self.main, move || b.display_frames())
    }
    pub fn set_origin(&self, x: f64, y: f64) {
        let b = self.backend.clone();
        run_main_sync(&self.main, move || place_inside(&*b, x, y));
    }
    pub fn drag_start(&self, cursor: (f64, f64)) {
        let f = self.frame();
        *self.drag.lock() = Some(Magnet::begin((f.x, f.y), (f.w, f.h), cursor));
    }
    pub fn drag_to(&self, cursor: (f64, f64)) {
        let Some(magnet) = *self.drag.lock() else {
            return;
        };
        let b = self.backend.clone();
        run_main_sync(&self.main, move || {
            let (x, y) = magnet.target(cursor, &b.display_frames());
            b.set_origin(x, y);
        });
    }
    pub fn drag_end(&self) -> bool {
        self.drag.lock().take().is_some()
    }
    fn stop_follow(&self) {
        if let Some(f) = self.follow.lock().take() {
            f.end();
        }
    }
    pub fn move_hold(&self, phase: Phase, cursor: Arc<dyn CursorSource>) {
        match phase {
            Phase::Down => {
                if self.follow.lock().is_some() || !self.guard.is_visible(PILL) {
                    return;
                }
                let f = self.frame();
                let from = cursor.position();
                let magnet = Magnet::begin((f.x, f.y), (f.w, f.h), from);
                let follow = Follow::start(
                    "lowk-pill-magnet",
                    self.main.clone(),
                    self.backend.clone(),
                    magnet,
                    from,
                    cursor,
                );
                *self.follow.lock() = Some(follow);
            }
            Phase::Up => {
                self.stop_follow();
                let _ = self.guard.apply(PILL);
            }
        }
    }
}

pub struct StuckCtl {
    guard: StealthGuard,
    main: Arc<dyn MainThread>,
    backend: Arc<dyn WindowBackend>,
}

impl StuckCtl {
    pub fn new(guard: StealthGuard, main: Arc<dyn MainThread>, backend: Arc<dyn WindowBackend>) -> Self {
        Self { guard, main, backend }
    }
    pub fn show(&self) -> Result<()> {
        self.guard.show(STUCK)?;
        let b = self.backend.clone();
        run_main_sync(&self.main, move || b.set_interaction(Interaction::Hover))
    }
    pub fn hide(&self) {
        let b = self.backend.clone();
        run_main_sync(&self.main, move || {
            let _ = b.set_interaction(Interaction::Passive);
        });
        self.guard.hide(STUCK);
    }
    pub fn is_visible(&self) -> bool {
        self.guard.is_visible(STUCK)
    }
    pub fn verify(&self) -> StealthStatus {
        self.guard.verify(STUCK)
    }
    pub fn frame(&self) -> Rect {
        let b = self.backend.clone();
        run_main_sync(&self.main, move || b.frame())
    }
    pub fn display_frames(&self) -> Vec<Rect> {
        let b = self.backend.clone();
        run_main_sync(&self.main, move || b.display_frames())
    }
    pub fn set_origin(&self, x: f64, y: f64) {
        let b = self.backend.clone();
        run_main_sync(&self.main, move || b.set_origin(x, y));
    }
}

pub struct AreaCtl {
    guard: StealthGuard,
    main: Arc<dyn MainThread>,
    backend: Arc<dyn WindowBackend>,
}

impl AreaCtl {
    pub(crate) fn new(
        guard: StealthGuard,
        main: Arc<dyn MainThread>,
        backend: Arc<dyn WindowBackend>,
    ) -> Self {
        Self { guard, main, backend }
    }
    pub fn open(&self) -> Result<bool> {
        if self.guard.panic_active() {
            return Err(AppError::new(ErrorCode::StealthUnavailable).with_detail("panic hide is engaged"));
        }
        self.guard.show(AREA)?;
        let b = self.backend.clone();
        let r = run_main_sync(&self.main, move || {
            match b.set_interaction(Interaction::Interactive) {
                Ok(()) => Ok(true),
                Err(_) => b.set_interaction(Interaction::Hover).map(|()| false),
            }
        });
        if r.is_err() {
            self.close();
        }
        r
    }
    pub fn close(&self) {
        let b = self.backend.clone();
        run_main_sync(&self.main, move || {
            let _ = b.set_interaction(Interaction::Passive);
        });
        self.guard.hide(AREA);
    }
    pub fn is_visible(&self) -> bool {
        self.guard.is_visible(AREA)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::fake::FakeBackend;
    use crate::policy::WindowPolicy;
    use lowk_types::fakes::InlineMainThread;
    use lowk_types::test_support::{CollectEventSink, FixedCursor};

    fn setup() -> (Arc<OverlayCtl>, FakeBackend, Arc<CollectEventSink>) {
        let main: Arc<dyn MainThread> = Arc::new(InlineMainThread);
        let guard = StealthGuard::new(main.clone());
        let fb = FakeBackend::new();
        guard
            .protect_backend(OVERLAY, WindowPolicy::OVERLAY, Arc::new(fb.clone()))
            .unwrap();
        let ctl = OverlayCtl::new(guard, main, Arc::new(fb.clone()));
        let sink = Arc::new(CollectEventSink::default());
        ctl.set_sink(sink.clone());
        (ctl, fb, sink)
    }

    #[test]
    fn a_placement_step_reaches_the_window_and_hiding_is_reported() {
        let (ctl, fb, _) = setup();
        let screen = fb.0.lock().displays[0];
        let rect = Rect {
            x: 420.0,
            y: 48.0,
            w: 600.0,
            h: 384.0,
        };
        let home = crate::magnet::Home::place(rect, &[screen]);
        let (mut p, step) = crate::placement::Placement::new(home, None, 1.0, &[screen]);
        let run = |step: crate::placement::Step| {
            if let Some(crate::placement::Native::Frame { panel, window, clip }) = step.native {
                ctl.set_frame(panel, window, clip);
            }
        };
        run(step);
        let shape = {
            let s = fb.0.lock();
            (s.window.map(|w| w.h), s.clip)
        };
        assert_eq!(shape, (Some(1800.0), true));
        run(p.apply(
            crate::placement::Intent::Scale {
                scale: 1.5,
                at: (0.0, 0.0),
            },
            &[screen],
        ));
        let scaled = {
            let s = fb.0.lock();
            (s.size, s.window.map(|w| (w.w, w.h)), s.clip)
        };
        assert_eq!(scaled, ((900.0, 576.0), Some((900.0, 1800.0)), true));
        run(p.apply(crate::placement::Intent::ResizeStart { height: 384.0 }, &[screen]));
        assert!(!fb.0.lock().clip);
        let hidden = Arc::new(AtomicBool::new(false));
        let seen = hidden.clone();
        ctl.on_hidden(Box::new(move || seen.store(true, Ordering::SeqCst)));
        ctl.hide();
        assert!(hidden.load(Ordering::SeqCst));
    }

    #[test]
    fn interactive_toggle_syncs_native_style_and_emits() {
        let (c, fb, sink) = setup();
        c.show().unwrap();
        c.set_mode(OverlayMode::Interactive).unwrap();
        assert_eq!(fb.0.lock().interaction, Some(Interaction::Interactive));
        assert_eq!(c.mode(), OverlayMode::Interactive);
        c.escape();
        assert_eq!(fb.0.lock().interaction, Some(Interaction::Passive));
        let evs = sink.0.lock().unwrap();
        let modes: Vec<_> = evs
            .iter()
            .filter_map(|e| match e {
                AppEvent::Overlay(OverlayEvent::Mode(m)) => Some(*m),
                _ => None,
            })
            .collect();
        assert_eq!(modes, vec![OverlayMode::Interactive, OverlayMode::Passive]);
    }

    #[test]
    fn typing_mode_is_refused_while_the_overlay_is_not_on_screen() {
        let (c, fb, sink) = setup();
        for _ in 0..2 {
            assert!(c.set_mode(OverlayMode::Interactive).is_err());
            assert_eq!(c.mode(), OverlayMode::Passive);
            assert_ne!(fb.0.lock().interaction, Some(Interaction::Interactive));
            assert!(!fb.0.lock().visible);
            c.show().unwrap();
            c.hide();
        }
        assert!(sink.0.lock().unwrap().is_empty(), "no mode was announced");
        c.show().unwrap();
        c.set_mode(OverlayMode::Interactive).unwrap();
        assert_eq!(c.mode(), OverlayMode::Interactive);
    }

    #[test]
    fn showing_a_visible_overlay_touches_nothing() {
        let (c, fb, _) = setup();
        c.show().unwrap();
        c.set_mode(OverlayMode::Interactive).unwrap();
        let before = fb.calls();
        c.show().unwrap();
        assert_eq!(fb.calls(), before, "typing mode would take the keyboard again");
        assert_eq!(c.mode(), OverlayMode::Interactive);
        c.hide();
        c.show().unwrap();
        assert!(fb.0.lock().visible);
    }

    #[test]
    fn typing_mode_does_not_outlive_a_hide_the_guard_made_itself() {
        let (c, fb, _) = setup();
        c.show().unwrap();
        c.set_mode(OverlayMode::Interactive).unwrap();
        fb.0.lock().refuse_flag = true;
        fb.0.lock().excluded = false;
        c.guard.on_policy_change();
        assert!(!fb.0.lock().visible, "the guard hid it");
        fb.0.lock().refuse_flag = false;
        c.show().unwrap();
        assert_eq!(c.mode(), OverlayMode::Passive);
        assert_ne!(fb.0.lock().interaction, Some(Interaction::Interactive));
    }

    #[test]
    fn a_dragged_overlay_stays_whole_on_the_screen() {
        let (c, fb, _) = setup();
        let screen = |x, w, h| Rect { x, y: 0.0, w, h };
        fb.0.lock().displays = vec![screen(0.0, 1440.0, 775.0), screen(1440.0, 1920.0, 1080.0)];
        fb.0.lock().size = (600.0, 360.0);
        let dragged = |x, y| {
            c.set_origin(x, y);
            fb.0.lock().origin
        };
        assert_eq!(dragged(420.0, 590.0), (420.0, 415.0));
        assert_eq!(dragged(-50.0, -20.0), (0.0, 0.0));
        assert_eq!(dragged(1300.0, 600.0), (1440.0, 600.0));
    }

    #[test]
    fn mode_flips_never_hide_or_reshow() {
        let (c, fb, _) = setup();
        c.show().unwrap();
        let count = |fb: &FakeBackend, n: &str| fb.calls().iter().filter(|c| c.as_str() == n).count();
        let (hides, shows) = (count(&fb, "hide"), count(&fb, "show"));
        for _ in 0..20 {
            for m in [
                OverlayMode::Interactive,
                OverlayMode::Passive,
                OverlayMode::Moving,
            ] {
                c.set_mode(m).unwrap();
                assert!(fb.0.lock().visible, "{m:?}");
            }
            c.escape();
        }
        assert_eq!((count(&fb, "hide"), count(&fb, "show")), (hides, shows));
        assert!(fb.0.lock().excluded);
    }

    #[test]
    fn hover_hold_toggles_click_through_without_flicker_or_focus() {
        let (c, fb, sink) = setup();
        c.show().unwrap();
        let count = |fb: &FakeBackend, n: &str| fb.calls().iter().filter(|c| c.as_str() == n).count();
        let (hides, shows) = (count(&fb, "hide"), count(&fb, "show"));
        assert_eq!(c.ignores_mouse(), Some(true));
        for _ in 0..10 {
            c.hover(Phase::Down);
            assert_eq!(c.mode(), OverlayMode::Hover);
            assert_eq!(c.ignores_mouse(), Some(false));
            assert!(fb.0.lock().excluded && fb.0.lock().visible);
            c.hover(Phase::Up);
            assert_eq!(c.mode(), OverlayMode::Passive);
            assert_eq!(c.ignores_mouse(), Some(true));
        }
        assert_eq!((count(&fb, "hide"), count(&fb, "show")), (hides, shows));
        let n = sink
            .0
            .lock()
            .unwrap()
            .iter()
            .filter(|e| matches!(e, AppEvent::Overlay(OverlayEvent::Mode(OverlayMode::Hover))))
            .count();
        assert_eq!(n, 10);
    }

    #[test]
    fn stealth_flag_unchanged_by_mode() {
        let (c, fb, _) = setup();
        c.show().unwrap();
        for m in [
            OverlayMode::Interactive,
            OverlayMode::Moving,
            OverlayMode::Passive,
        ] {
            c.set_mode(m).unwrap();
            assert!(fb.0.lock().excluded, "{m:?}");
        }
    }

    #[test]
    fn losing_focus_never_ends_interactive_mode() {
        let (c, fb, sink) = setup();
        c.show().unwrap();
        c.set_mode(OverlayMode::Interactive).unwrap();
        fb.0.lock().interaction = Some(Interaction::Passive);
        let (calls_before, modes_before) = (fb.calls().len(), sink.0.lock().unwrap().len());
        for _ in 0..5 {
            c.on_window_event(WindowEventKind::Focused(false));
            c.on_window_event(WindowEventKind::Focused(true));
            c.on_window_event(WindowEventKind::Focused(false));
        }
        assert_eq!(c.mode(), OverlayMode::Interactive);
        assert_eq!(sink.0.lock().unwrap().len(), modes_before, "no mode event");
        assert!(
            fb.calls()[calls_before..]
                .iter()
                .all(|x| !x.starts_with("interaction:")),
            "the native style is left alone"
        );
        c.escape();
        assert_eq!(c.mode(), OverlayMode::Passive);
        c.set_mode(OverlayMode::Interactive).unwrap();
        c.set_mode(OverlayMode::Passive).unwrap();
        assert_eq!(c.mode(), OverlayMode::Passive);
    }

    #[test]
    fn holds_while_interactive_and_unfocused_restore_interactive() {
        let (c, fb, _) = setup();
        c.show().unwrap();
        c.set_mode(OverlayMode::Interactive).unwrap();
        c.on_window_event(WindowEventKind::Focused(false));
        c.hover(Phase::Down);
        c.hover(Phase::Up);
        assert_eq!(c.mode(), OverlayMode::Interactive);
        assert_eq!(fb.0.lock().interaction, Some(Interaction::Interactive));
    }

    struct Path(Mutex<Vec<(f64, f64)>>);
    impl CursorSource for Path {
        fn position(&self) -> (f64, f64) {
            let mut v = self.0.lock();
            if v.len() > 1 {
                v.remove(0)
            } else {
                v[0]
            }
        }
    }

    #[test]
    fn magnet_follows_then_restores_mode_and_stays_stealth() {
        let (c, fb, _) = setup();
        c.show().unwrap();
        c.set_mode(OverlayMode::Interactive).unwrap();
        fb.0.lock().origin = (100.0, 100.0);
        let path = Arc::new(Path(Mutex::new(vec![(150.0, 150.0), (400.0, 300.0)])));
        c.move_hold_with(Phase::Down, path);
        assert_eq!(c.mode(), OverlayMode::Moving);
        std::thread::sleep(Duration::from_millis(80));
        c.move_hold_with(Phase::Up, Arc::new(FixedCursor(0.0, 0.0)));
        assert_eq!(c.mode(), OverlayMode::Interactive);
        assert_eq!(fb.0.lock().origin, (350.0, 250.0));
        assert!(fb.0.lock().excluded);
    }

    #[test]
    fn move_down_ignored_when_hidden() {
        let (c, _fb, _) = setup();
        c.move_hold_with(Phase::Down, Arc::new(FixedCursor(1.0, 1.0)));
        assert_eq!(c.mode(), OverlayMode::Passive);
    }

    #[test]
    fn hide_drops_interactive() {
        let (c, _fb, _) = setup();
        c.show().unwrap();
        c.set_mode(OverlayMode::Interactive).unwrap();
        c.hide();
        assert_eq!(c.mode(), OverlayMode::Passive);
    }

    struct Black;
    impl ScreenGrab for Black {
        fn grab(&self, _: Rect) -> Result<(Vec<u8>, u32, u32)> {
            Ok((vec![0; 4], 1, 1))
        }
    }

    #[test]
    fn selftest_says_whether_the_screen_was_looked_at() {
        let (c, ..) = setup();
        c.set_selftest_capture(Arc::new(Black));
        assert!(!c.selftest().unwrap().pixels_checked, "overlay not on screen");
        c.show().unwrap();
        assert!(c.selftest().unwrap().pixels_checked);
    }

    #[test]
    fn selftest_reports_flag_state() {
        let (c, ..) = setup();
        c.show().unwrap();
        let r = c.selftest().unwrap();
        assert!(r.overlay_hidden);
        assert!(!r.main_visible);
    }

    fn pill_setup() -> (PillCtl, FakeBackend) {
        let main: Arc<dyn MainThread> = Arc::new(InlineMainThread);
        let guard = StealthGuard::new(main.clone());
        let fb = FakeBackend::new();
        guard
            .protect_backend(PILL, WindowPolicy::PILL, Arc::new(fb.clone()))
            .unwrap();
        {
            let mut s = fb.0.lock();
            s.size = (22.0, 88.0);
            s.displays = vec![Rect {
                x: 0.0,
                y: 0.0,
                w: 1000.0,
                h: 800.0,
            }];
        }
        (PillCtl::new(guard, main, Arc::new(fb.clone())), fb)
    }

    #[test]
    fn pill_remembered_origin_and_magnet() {
        let (p, fb) = pill_setup();
        p.show(PillEdge::Right).unwrap();
        assert_eq!(fb.0.lock().origin, (978.0, 356.0));
        p.hide();
        p.show_with(PillEdge::Right, |_| Some((300.0, 200.0))).unwrap();
        assert_eq!(fb.0.lock().origin, (300.0, 200.0));
        p.hide();
        p.show_with(PillEdge::Right, |_| Some((5000.0, -50.0))).unwrap();
        assert_eq!(fb.0.lock().origin, (978.0, 0.0), "clamped into the display");
        let path = Arc::new(Path(Mutex::new(vec![(985.0, 10.0), (500.0, 400.0)])));
        p.move_hold(Phase::Down, path);
        std::thread::sleep(Duration::from_millis(80));
        p.move_hold(Phase::Up, Arc::new(FixedCursor(0.0, 0.0)));
        assert_eq!(fb.0.lock().origin, (493.0, 390.0));
        assert!(fb.0.lock().excluded && fb.0.lock().visible);
    }

    #[test]
    fn the_pill_comes_back_on_the_display_it_was_on() {
        let (p, fb) = pill_setup();
        let screen = |x| Rect {
            x,
            y: 0.0,
            w: 1000.0,
            h: 800.0,
        };
        fb.0.lock().displays = vec![screen(0.0), screen(1000.0)];
        let second = |d: &Rect| (d.x > 0.0).then_some((1300.0, 200.0));
        p.show_with(PillEdge::Right, second).unwrap();
        assert_eq!(fb.0.lock().origin, (1300.0, 200.0), "saved on the second display");
        p.hide();
        p.show(PillEdge::Right).unwrap();
        assert_eq!(fb.0.lock().origin, (1978.0, 356.0), "nothing saved: it stays");
    }

    #[derive(Default)]
    struct BusyMain(std::sync::atomic::AtomicUsize);
    impl MainThread for BusyMain {
        fn run(&self, _: Box<dyn FnOnce() + Send>) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
        fn is_main(&self) -> bool {
            true
        }
    }

    #[test]
    fn a_held_pill_never_piles_up_work_on_a_busy_main_thread() {
        let main = Arc::new(BusyMain::default());
        let guard = StealthGuard::new(main.clone());
        let fb = Arc::new(FakeBackend::new());
        guard
            .protect_backend(PILL, WindowPolicy::PILL, fb.clone())
            .unwrap();
        let p = PillCtl::new(guard, main.clone(), fb);
        p.show(PillEdge::Right).unwrap();
        let path = Arc::new(Path(Mutex::new(vec![(1.0, 1.0), (50.0, 50.0)])));
        p.move_hold(Phase::Down, path);
        std::thread::sleep(Duration::from_millis(80));
        p.move_hold(Phase::Up, Arc::new(FixedCursor(1.0, 1.0)));
        assert_eq!(main.0.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_dragged_pill_moves_as_far_as_the_native_cursor() {
        let (p, fb) = pill_setup();
        p.show_with(PillEdge::Right, |_| Some((300.0, 200.0))).unwrap();
        p.drag_start((310.0, 210.0));
        p.drag_to((460.0, 240.0));
        assert_eq!(fb.0.lock().origin, (450.0, 230.0));
    }

    #[test]
    fn a_shown_pill_takes_the_mouse() {
        let (p, fb) = pill_setup();
        let takes = |fb: &FakeBackend| fb.ignores_mouse() == Some(false);
        for _ in 0..2 {
            p.show(PillEdge::Right).unwrap();
            assert_eq!(fb.0.lock().interaction, Some(Interaction::Hover));
            p.guard.on_policy_change();
            assert!(takes(&fb));
            p.hide();
            assert!(!takes(&fb));
        }
    }

    struct Hand(Mutex<(f64, f64)>);
    impl CursorSource for Hand {
        fn position(&self) -> (f64, f64) {
            *self.0.lock()
        }
    }

    #[test]
    fn a_held_move_key_moves_nothing_until_the_cursor_moves() {
        let (c, over, _) = setup();
        let (p, pill) = pill_setup();
        for fb in [&over, &pill] {
            let screen = |x| Rect {
                x,
                y: 0.0,
                w: 1440.0,
                h: 900.0,
            };
            fb.0.lock().displays = vec![screen(0.0), screen(1440.0)];
        }
        c.show().unwrap();
        p.show(PillEdge::Left).unwrap();
        over.0.lock().origin = (100.0, 100.0);
        pill.0.lock().origin = (0.0, 100.0);
        let hand = Arc::new(Hand(Mutex::new((2000.0, 500.0))));
        c.move_hold_with(Phase::Down, hand.clone());
        p.move_hold(Phase::Down, hand.clone());
        for at in [(2000.0, 500.0), (2002.0, 502.0)] {
            *hand.0.lock() = at;
            std::thread::sleep(Duration::from_millis(80));
            assert_eq!(over.0.lock().origin, (100.0, 100.0), "{at:?}");
            assert_eq!(pill.0.lock().origin, (0.0, 100.0), "{at:?}");
        }
        *hand.0.lock() = (2100.0, 500.0);
        std::thread::sleep(Duration::from_millis(80));
        assert_eq!(over.0.lock().origin, (1440.0, 100.0));
        assert_eq!(pill.0.lock().origin, (1440.0, 100.0));
        c.move_hold_with(Phase::Up, hand.clone());
        p.move_hold(Phase::Up, hand);
    }

    #[test]
    fn pill_origin_edges() {
        let d = Rect {
            x: 0.0,
            y: 0.0,
            w: 1000.0,
            h: 800.0,
        };
        assert_eq!(pill_origin(PillEdge::Right, (6.0, 80.0), d), (994.0, 360.0));
        assert_eq!(pill_origin(PillEdge::Left, (6.0, 80.0), d), (0.0, 360.0));
        assert_eq!(pill_origin(PillEdge::Top, (80.0, 6.0), d), (460.0, 0.0));
        assert_eq!(pill_origin(PillEdge::Bottom, (80.0, 6.0), d), (460.0, 794.0));
    }

    #[test]
    fn area_window_is_stealth_takes_input_while_open_and_gives_it_back() {
        let main: Arc<dyn MainThread> = Arc::new(InlineMainThread);
        let guard = StealthGuard::new(main.clone());
        let fb = FakeBackend::new();
        guard
            .protect_backend(AREA, WindowPolicy::AREA, Arc::new(fb.clone()))
            .unwrap();
        let a = AreaCtl::new(guard.clone(), main, Arc::new(fb.clone()));
        assert!(fb.0.lock().excluded, "flag set before the first show");
        assert!(a.open().unwrap());
        {
            let s = fb.0.lock();
            assert!(s.visible && s.excluded);
            assert_eq!(s.interaction, Some(Interaction::Interactive));
            let show = s.calls.iter().position(|c| c == "show").unwrap();
            let apply = s.calls.iter().position(|c| c == "apply").unwrap();
            assert!(apply < show, "apply before show");
        }
        a.close();
        let s = fb.0.lock();
        assert!(!s.visible);
        assert_eq!(s.interaction, Some(Interaction::Passive));
        drop(s);
        guard.set_panic(true);
        assert!(a.open().is_err(), "no selection window under panic hide");
        assert!(!fb.0.lock().visible);
    }
}
