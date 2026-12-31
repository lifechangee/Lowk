use crate::backend::{unavailable, Readback, WindowBackend};
use crate::mode::Interaction;
use crate::policy::{WindowPolicy, WindowRole};
use crate::RawWindow;
use block2::RcBlock;
use lowk_types::{Rect, Result};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObjectProtocol};
use objc2::{define_class, msg_send, sel, ClassType, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::{
    MainThreadMarker, NSArray, NSDictionary, NSNotification, NSOperationQueue, NSPoint, NSRect, NSRunLoop,
    NSRunLoopCommonModes, NSSize, NSString, NSTimer,
};
use parking_lot::Mutex;
use raw_window_handle::RawWindowHandle;
use std::collections::HashSet;
use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};

const SCREEN_SAVER_LEVEL: isize = 1000;
const EVERYWHERE: NSWindowCollectionBehavior = NSWindowCollectionBehavior(
    NSWindowCollectionBehavior::CanJoinAllSpaces.0
        | NSWindowCollectionBehavior::Stationary.0
        | NSWindowCollectionBehavior::IgnoresCycle.0
        | NSWindowCollectionBehavior::FullScreenAuxiliary.0,
);

extern "C" {
    fn object_setClass(obj: *mut c_void, cls: *const c_void) -> *const c_void;
    fn CGWindowListCopyWindowInfo(option: u32, relative_to: u32) -> *mut c_void;
}

static CAN_KEY: LazyLock<Mutex<HashSet<usize>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

define_class!(
    #[unsafe(super(NSPanel))]
    #[thread_kind = MainThreadOnly]
    #[name = "LowkPanel"]
    struct LowkPanel;

    // SAFETY: LowkPanel only overrides the two window-key predicates and the screen constraint and adds no state.
    unsafe impl NSObjectProtocol for LowkPanel {}

    impl LowkPanel {
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key_window(&self) -> bool {
            CAN_KEY.lock().contains(&(self as *const Self as usize))
        }
        #[unsafe(method(canBecomeMainWindow))]
        fn can_become_main_window(&self) -> bool {
            false
        }
        #[unsafe(method(constrainFrameRect:toScreen:))]
        fn constrain_frame_rect(&self, frame: NSRect, _screen: Option<&NSScreen>) -> NSRect {
            frame
        }
    }
);

struct Win {
    win: Retained<NSWindow>,
    prev_front_pid: Mutex<Option<i32>>,
    spare: Arc<Mutex<Spare>>,
    aim: Mutex<Option<Retained<NSTimer>>>,
    polls: AtomicBool,
    rejoining: Arc<AtomicBool>,
}

#[derive(Clone, Copy, Default)]
struct Spare {
    above: f64,
    below: f64,
}

fn polls_the_pointer(role: WindowRole) -> bool {
    role == WindowRole::Overlay
}

fn catch_only_the_panel(win: &NSWindow, spare: Spare) {
    if NSEvent::pressedMouseButtons() != 0 {
        return;
    }
    let (p, f) = (NSEvent::mouseLocation(), win.frame());
    let inside = p.x >= f.origin.x
        && p.x < f.origin.x + f.size.width
        && p.y >= f.origin.y + spare.below
        && p.y < f.origin.y + f.size.height - spare.above;
    if win.ignoresMouseEvents() == inside {
        win.setIgnoresMouseEvents(!inside);
    }
}
// SAFETY: only touched on the main thread (guaranteed by the guard / controller).
unsafe impl Send for Win {}
// SAFETY: same invariant as `Send` above.
unsafe impl Sync for Win {}

fn mtm() -> MainThreadMarker {
    // SAFETY: the crate contract is "native calls only on the main thread".
    unsafe { MainThreadMarker::new_unchecked() }
}

pub fn make_backend(w: &RawWindow) -> Result<Arc<dyn WindowBackend>> {
    let win: Retained<NSWindow> = match w.handle() {
        RawWindowHandle::AppKit(h) => {
            // SAFETY: the pointer is a live NSView supplied by the window toolkit.
            let view: &NSView = unsafe { h.ns_view.cast::<NSView>().as_ref() };
            view.window().ok_or_else(|| unavailable("NSView has no window"))?
        }
        _ => return Err(unavailable("not an AppKit window handle")),
    };
    Ok(Arc::new(Win {
        win,
        prev_front_pid: Mutex::new(None),
        spare: Arc::default(),
        aim: Mutex::new(None),
        polls: AtomicBool::new(false),
        rejoining: Arc::default(),
    }))
}

fn primary_height() -> f64 {
    NSScreen::screens(mtm())
        .firstObject()
        .map(|s| s.frame().size.height)
        .unwrap_or(0.0)
}

fn prevent_panel_activation(w: &(impl NSObjectProtocol + objc2::Message)) -> bool {
    if !w.respondsToSelector(sel!(_setPreventsActivation:)) {
        tracing::warn!("overlay may activate the app on click: panel activation SPI unavailable");
        return false;
    }
    // SAFETY: the receiver is an NSWindow (or the test double below), and this SPI takes BOOL.
    unsafe {
        let _: () = msg_send![w, _setPreventsActivation: true];
    }
    true
}

impl Win {
    fn panel(&self) -> &NSPanel {
        // SAFETY: only called after `prepare` swapped the class (stealth roles).
        unsafe { &*(Retained::as_ptr(&self.win) as *const NSPanel) }
    }

    fn aim(&self, on: bool) {
        if let Some(t) = self.aim.lock().take() {
            t.invalidate();
        }
        self.win.setIgnoresMouseEvents(!on);
        if !on || !self.polls.load(Ordering::SeqCst) {
            return;
        }
        catch_only_the_panel(&self.win, *self.spare.lock());
        let (win, spare) = (self.win.clone(), self.spare.clone());
        let tick = RcBlock::new(move |_: NonNull<NSTimer>| catch_only_the_panel(&win, *spare.lock()));
        // SAFETY: the timer lives on the main run loop and its block only touches the window there.
        let timer = unsafe { NSTimer::timerWithTimeInterval_repeats_block(0.008, true, &tick) };
        // SAFETY: called on the main thread with a valid timer and mode.
        unsafe { NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes) };
        *self.aim.lock() = Some(timer);
    }

    fn sharing_state(&self) -> Option<bool> {
        let num = self.win.windowNumber() as u32;
        // SAFETY: CF "copy" function returns +1 or null; we release it.
        unsafe {
            let raw = CGWindowListCopyWindowInfo(1 << 3, num);
            if raw.is_null() {
                return None;
            }
            let arr: Retained<NSArray<NSDictionary<NSString, AnyObject>>> = Retained::from_raw(raw.cast())?;
            let d = arr.firstObject()?;
            let v = d.objectForKey(&NSString::from_str("kCGWindowSharingState"))?;
            let n: i32 = msg_send![&*v, intValue];
            Some(n == 0)
        }
    }

    fn assert_stealth_attrs(&self) {
        let w = &self.win;
        let p = self.panel();
        p.setFloatingPanel(true);
        p.setHidesOnDeactivate(false);
        w.setLevel(SCREEN_SAVER_LEVEL);
        if !self.rejoining.load(Ordering::SeqCst) {
            w.setCollectionBehavior(EVERYWHERE);
        }
        w.setStyleMask(w.styleMask() | NSWindowStyleMask::NonactivatingPanel);
        // OS: setStyleMask does not update the WindowServer prevents-activation tag of a window class-swapped to NSPanel (FB16484811) https://developer.apple.com/documentation/appkit/nswindow/stylemask
        prevent_panel_activation(&**w);
        w.setCanHide(false);
    }

    fn readback(&self, p: &WindowPolicy) -> Readback {
        let st = self.win.sharingType();
        let ws = self.sharing_state();
        Readback {
            capture_excluded: st == NSWindowSharingType::None,
            window_server_excluded: if self.win.isVisible() { ws } else { None },
            detail: format!(
                "sharingType={} want_excluded={} cgSharingExcluded={:?} level={} visible={} winnum={}",
                st.0,
                p.capture_excluded,
                ws,
                self.win.level(),
                self.win.isVisible(),
                self.win.windowNumber()
            ),
        }
    }
}

impl WindowBackend for Win {
    fn prepare(&self, policy: &WindowPolicy) -> Result<()> {
        self.polls.store(polls_the_pointer(policy.role), Ordering::SeqCst);
        if policy.hidden_from_switchers {
            let is_panel = self.win.isKindOfClass(NSPanel::class());
            if !is_panel {
                let cls = mtm().alloc::<LowkPanel>();
                let _ = cls;
                let target = LowkPanel::class();
                // SAFETY: LowkPanel only overrides three methods and adds no ivars,
                // so the instance layout is identical (spike-proven).
                unsafe {
                    object_setClass(
                        Retained::as_ptr(&self.win) as *mut c_void,
                        target as *const _ as *const c_void,
                    );
                }
            }
            self.assert_stealth_attrs();
            let p = self.panel();
            p.setBecomesKeyOnlyIfNeeded(false);
            self.win.setOpaque(false);
            self.win.setHasShadow(policy.role == WindowRole::Stuck);
            self.win.setIgnoresMouseEvents(true);
        }
        Ok(())
    }

    fn apply(&self, policy: &WindowPolicy) -> Result<Readback> {
        let want = if policy.capture_excluded {
            NSWindowSharingType::None
        } else {
            NSWindowSharingType::ReadOnly
        };
        // OS: `NSWindowSharingNone` keeps the window out of screen capture and sharing https://developer.apple.com/documentation/appkit/nswindow/sharingtype
        if self.win.sharingType() != want {
            self.win.setSharingType(want);
        }
        if policy.hidden_from_switchers {
            self.assert_stealth_attrs();
        }
        Ok(self.readback(policy))
    }

    fn verify(&self, policy: &WindowPolicy) -> Readback {
        self.readback(policy)
    }

    fn show(&self, policy: &WindowPolicy) -> Result<()> {
        if policy.role == WindowRole::Main || policy.activates {
            self.win.makeKeyAndOrderFront(None);
        } else {
            self.win.orderFrontRegardless();
        }
        Ok(())
    }

    fn hide(&self) {
        self.win.orderOut(None);
    }

    fn is_visible(&self) -> bool {
        self.win.isVisible()
    }

    fn rejoin_desktops(&self) -> bool {
        let missing = self.win.isVisible() && !self.win.isOnActiveSpace();
        if !missing || self.rejoining.swap(true, Ordering::SeqCst) {
            return false;
        }
        self.win
            .setCollectionBehavior(NSWindowCollectionBehavior::Default);
        let (win, rejoining) = (self.win.clone(), self.rejoining.clone());
        let join = RcBlock::new(move |_: NonNull<NSTimer>| {
            win.setCollectionBehavior(EVERYWHERE);
            rejoining.store(false, Ordering::SeqCst);
        });
        // SAFETY: the timer lives on the main run loop and its block only touches the window there.
        let timer = unsafe { NSTimer::timerWithTimeInterval_repeats_block(0.1, false, &join) };
        // SAFETY: called on the main thread with a valid timer and mode.
        unsafe { NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes) };
        true
    }

    fn set_interaction(&self, i: Interaction) -> Result<()> {
        let key = Retained::as_ptr(&self.win) as usize;
        match i {
            Interaction::Interactive => {
                CAN_KEY.lock().insert(key);
                *self.prev_front_pid.lock() = NSWorkspace::sharedWorkspace()
                    .frontmostApplication()
                    .map(|a| a.processIdentifier());
                self.aim(true);
                self.win.makeKeyAndOrderFront(None);
                if !self.win.isKeyWindow() {
                    CAN_KEY.lock().remove(&key);
                    self.aim(false);
                    return Err(unavailable("overlay could not become key window"));
                }
            }
            Interaction::Hover => {
                CAN_KEY.lock().remove(&key);
                self.aim(true);
            }
            Interaction::Passive => {
                CAN_KEY.lock().remove(&key);
                self.aim(false);
                if self.win.isKeyWindow() {
                    let _ = self.win.makeFirstResponder(None);
                    self.win.orderBack(None);
                    self.win.orderFrontRegardless();
                }
                *self.prev_front_pid.lock() = None;
            }
        }
        Ok(())
    }

    fn frame(&self) -> Rect {
        let f = self.win.frame();
        let spare = *self.spare.lock();
        crate::magnet::flip_y(
            Rect {
                x: f.origin.x,
                y: f.origin.y + spare.below,
                w: f.size.width,
                h: f.size.height - spare.above - spare.below,
            },
            primary_height(),
        )
    }

    fn set_origin(&self, x: f64, y: f64) {
        self.win.setFrameTopLeftPoint(NSPoint {
            x,
            y: primary_height() - y + self.spare.lock().above,
        });
    }

    fn set_frame(&self, panel: Rect, window: Rect, _clip: bool) {
        *self.spare.lock() = Spare {
            above: panel.y - window.y,
            below: window.y + window.h - panel.y - panel.h,
        };
        let f = crate::magnet::flip_y(window, primary_height());
        let f = NSRect::new(NSPoint::new(f.x, f.y), NSSize::new(f.w, f.h));
        if self.win.frame() != f {
            self.win.setFrame_display(f, true);
            let got = self.win.frame();
            if got != f {
                tracing::warn!(?got, want = ?f, "overlay window was not placed as asked");
            }
        }
    }

    fn display_frames(&self) -> Vec<Rect> {
        let ph = primary_height();
        NSScreen::screens(mtm())
            .iter()
            .map(|s| {
                let f = s.visibleFrame();
                crate::magnet::flip_y(
                    Rect {
                        x: f.origin.x,
                        y: f.origin.y,
                        w: f.size.width,
                        h: f.size.height,
                    },
                    ph,
                )
            })
            .collect()
    }

    fn is_key(&self) -> bool {
        self.win.isKeyWindow()
    }

    fn ignores_mouse(&self) -> Option<bool> {
        Some(self.win.ignoresMouseEvents())
    }
}

pub fn install_observers(
    _overlay: &RawWindow,
    on_change: Arc<dyn Fn() + Send + Sync>,
    on_displays: Arc<dyn Fn() + Send + Sync>,
) {
    let add = |center: &objc2_foundation::NSNotificationCenter,
               name: &objc2_foundation::NSNotificationName,
               then: &Arc<dyn Fn() + Send + Sync>| {
        let cb = then.clone();
        let block = RcBlock::new(move |_n: NonNull<NSNotification>| cb());
        // SAFETY: block is valid for the observer's life (leaked: observers live for the process).
        unsafe {
            let tok: Retained<AnyObject> =
                Retained::cast_unchecked(center.addObserverForName_object_queue_usingBlock(
                    Some(name),
                    None,
                    Some(&NSOperationQueue::mainQueue()),
                    &block,
                ));
            std::mem::forget(tok);
        }
        std::mem::forget(block);
    };
    // SAFETY: notification-name statics are valid for the process lifetime.
    unsafe {
        let ws = NSWorkspace::sharedWorkspace().notificationCenter();
        add(&ws, NSWorkspaceActiveSpaceDidChangeNotification, &on_change);
        add(&ws, NSWorkspaceDidWakeNotification, &on_change);
        let app = objc2_foundation::NSNotificationCenter::defaultCenter();
        for then in [&on_change, &on_displays] {
            add(&app, NSApplicationDidChangeScreenParametersNotification, then);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2::{AnyThread, DefinedClass};
    use objc2_foundation::NSObject;
    use std::cell::Cell;

    define_class!(
        #[unsafe(super(NSObject))]
        #[ivars = Cell<bool>]
        struct ActivationProbe;

        // SAFETY: the test double adds only an ivar and one method.
        unsafe impl NSObjectProtocol for ActivationProbe {}

        impl ActivationProbe {
            #[unsafe(method(_setPreventsActivation:))]
            fn set_prevents_activation(&self, prevents: bool) {
                self.ivars().set(prevents);
            }
        }
    );

    #[test]
    fn converted_panel_explicitly_prevents_window_server_activation() {
        let probe = ActivationProbe::alloc().set_ivars(Cell::new(false));
        // SAFETY: `probe` was allocated just above and `init` is the NSObject initialiser.
        let probe: Retained<ActivationProbe> = unsafe { msg_send![super(probe), init] };
        for _ in 0..2 {
            assert!(prevent_panel_activation(&*probe));
            assert!(
                probe.ivars().get(),
                "must send YES, independent of key eligibility"
            );
        }
    }

    #[test]
    fn only_the_overlay_polls_the_pointer() {
        assert!(polls_the_pointer(WindowRole::Overlay));
        for role in [
            WindowRole::Pill,
            WindowRole::Stuck,
            WindowRole::Area,
            WindowRole::Main,
        ] {
            assert!(!polls_the_pointer(role), "{role:?}");
        }
    }

    #[test]
    fn missing_activation_spi_is_a_noop() {
        let object = NSObject::new();
        assert!(!prevent_panel_activation(&*object));
    }
}
