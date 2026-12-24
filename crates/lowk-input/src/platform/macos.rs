use super::{confirm_stale, take_resync, HookError, HookHandle, HookInfo, LiveInfo, PermSnapshot};
use crate::engine::Engine;
use crate::health::{OsSample, Supervisor, TapOs, WAKE_GAP};
use crate::keys::from_mac_vk;
use crate::matcher::Raw;
use lowk_types::{Mods, MouseBtn, PermKind};
use std::ffi::c_void;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU8, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

type CFTypeRef = *mut c_void;

#[repr(C)]
#[derive(Clone, Copy)]
struct CGPoint {
    x: f64,
    y: f64,
}

type TapCallback = extern "C" fn(*mut c_void, u32, CFTypeRef, *mut c_void) -> CFTypeRef;

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGEventTapCreate(
        tap: u32,
        place: u32,
        options: u32,
        events_of_interest: u64,
        callback: TapCallback,
        user_info: *mut c_void,
    ) -> CFTypeRef;
    fn CGEventTapEnable(tap: CFTypeRef, enable: bool);
    fn CGEventTapIsEnabled(tap: CFTypeRef) -> bool;
    fn CGEventSourceKeyState(state: i32, key: u16) -> bool;
    fn CGEventSourceButtonState(state: i32, button: u32) -> bool;
    fn CGEventSourceFlagsState(state: i32) -> u64;
    fn CGEventGetIntegerValueField(event: CFTypeRef, field: u32) -> i64;
    fn CGEventKeyboardGetUnicodeString(event: CFTypeRef, max: usize, len: *mut usize, out: *mut u16);
    fn CGEventGetFlags(event: CFTypeRef) -> u64;
    fn CGEventGetLocation(event: CFTypeRef) -> CGPoint;
    fn CGEventCreate(source: CFTypeRef) -> CFTypeRef;
    fn CGPreflightListenEventAccess() -> bool;
    fn CGRequestListenEventAccess() -> bool;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    static kCFRunLoopCommonModes: CFTypeRef;
    static kCFRunLoopDefaultMode: CFTypeRef;
    fn CFMachPortIsValid(port: CFTypeRef) -> bool;
    fn CFRunLoopRunInMode(mode: CFTypeRef, seconds: f64, return_after_source: bool) -> i32;
    fn CFRunLoopRemoveSource(rl: CFTypeRef, source: CFTypeRef, mode: CFTypeRef);
    fn CFMachPortCreateRunLoopSource(alloc: CFTypeRef, port: CFTypeRef, order: isize) -> CFTypeRef;
    fn CFMachPortInvalidate(port: CFTypeRef);
    fn CFRunLoopGetCurrent() -> CFTypeRef;
    fn CFRunLoopAddSource(rl: CFTypeRef, source: CFTypeRef, mode: CFTypeRef);
    fn CFRunLoopStop(rl: CFTypeRef);
    fn CFRelease(cf: CFTypeRef);
    fn CFRetain(cf: CFTypeRef) -> CFTypeRef;
}

#[repr(C)]
struct TimebaseInfo {
    numer: u32,
    denom: u32,
}

extern "C" {
    fn mach_absolute_time() -> u64;
    fn mach_continuous_time() -> u64;
    fn mach_timebase_info(info: *mut TimebaseInfo) -> i32;
}

fn mach_clocks_ns() -> (u64, u64) {
    let mut tb = TimebaseInfo { numer: 0, denom: 0 };
    // SAFETY: plain libSystem calls with a valid out pointer.
    let (c, a) = unsafe {
        mach_timebase_info(&mut tb);
        (mach_continuous_time(), mach_absolute_time())
    };
    let f = |t: u64| (t as u128 * tb.numer.max(1) as u128 / tb.denom.max(1) as u128) as u64;
    (f(c), f(a))
}

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXIsProcessTrusted() -> bool;
}

const LEFT_DOWN: u32 = 1;
const KEY_DOWN: u32 = 10;
const KEY_UP: u32 = 11;
const FLAGS_CHANGED: u32 = 12;
const OTHER_DOWN: u32 = 25;
const OTHER_UP: u32 = 26;
const TAP_DISABLED_TIMEOUT: u32 = 0xFFFF_FFFE;
const TAP_DISABLED_USER: u32 = 0xFFFF_FFFF;

const FIELD_AUTOREPEAT: u32 = 8;
const FIELD_KEYCODE: u32 = 9;
const FIELD_BUTTON: u32 = 3;

const FLAG_SHIFT: u64 = 0x2_0000;
const FLAG_CTRL: u64 = 0x4_0000;
const FLAG_ALT: u64 = 0x8_0000;
const FLAG_CMD: u64 = 0x10_0000;

fn mods_from_flags(f: u64) -> Mods {
    Mods {
        shift: f & FLAG_SHIFT != 0,
        ctrl: f & FLAG_CTRL != 0,
        alt: f & FLAG_ALT != 0,
        meta: f & FLAG_CMD != 0,
    }
}
fn pack(m: Mods) -> u8 {
    m.shift as u8 | (m.ctrl as u8) << 1 | (m.alt as u8) << 2 | (m.meta as u8) << 3
}

fn button_from_number(n: i64) -> MouseBtn {
    match n {
        2 => MouseBtn::Middle,
        3 => MouseBtn::Back,
        4 => MouseBtn::Forward,
        n => MouseBtn::Other(n.clamp(0, 255) as u8),
    }
}

struct Ctx {
    engine: Arc<Engine>,
    tap: AtomicPtr<c_void>,
    last_mods: AtomicU8,
}

fn event_char(event: CFTypeRef) -> Option<char> {
    let (mut buf, mut len) = ([0u16; 4], 0usize);
    // SAFETY: `event` is valid for the duration of the callback; the buffer holds `max` units.
    unsafe { CGEventKeyboardGetUnicodeString(event, buf.len(), &mut len, buf.as_mut_ptr()) };
    char::decode_utf16(buf.into_iter().take(len)).next()?.ok()
}

fn handle(ctx: &Ctx, ty: u32, event: CFTypeRef) -> bool {
    // OS: the system disables a tap whose callback is too slow and only reports it as an event https://developer.apple.com/documentation/coregraphics/cgeventtype/tapdisabledbytimeout
    if ty == TAP_DISABLED_TIMEOUT || ty == TAP_DISABLED_USER {
        let tap = ctx.tap.load(Ordering::Acquire);
        if !tap.is_null() {
            // SAFETY: `tap` is the live event-tap port loaded from the context.
            unsafe { CGEventTapEnable(tap, true) };
        }
        ctx.last_mods.store(0, Ordering::Relaxed);
        ctx.engine.on_raw(Raw::Reset);
        return false;
    }
    if ty == LEFT_DOWN {
        ctx.engine.click();
        return false;
    }
    // SAFETY: `event` is valid for the duration of the callback.
    let flags = unsafe { CGEventGetFlags(event) };
    let mods = mods_from_flags(flags);
    if ctx.last_mods.swap(pack(mods), Ordering::Relaxed) != pack(mods) {
        ctx.engine.on_raw(Raw::Mods(mods));
    }
    match ty {
        KEY_DOWN | KEY_UP => {
            // SAFETY: `event` is valid for the duration of the callback.
            let (vk, rep) = unsafe {
                (
                    CGEventGetIntegerValueField(event, FIELD_KEYCODE),
                    CGEventGetIntegerValueField(event, FIELD_AUTOREPEAT),
                )
            };
            let key = Raw::Key {
                code: from_mac_vk(vk as u16),
                down: ty == KEY_DOWN,
                repeat: rep != 0,
            };
            ctx.engine.on_key(key, || event_char(event))
        }
        OTHER_DOWN | OTHER_UP => {
            // SAFETY: `event` is valid for the duration of the callback.
            let n = unsafe { CGEventGetIntegerValueField(event, FIELD_BUTTON) };
            ctx.engine.on_raw(Raw::Mouse {
                button: button_from_number(n),
                down: ty == OTHER_DOWN,
            })
        }
        _ => false,
    }
}

extern "C" fn callback(_proxy: *mut c_void, ty: u32, event: CFTypeRef, info: *mut c_void) -> CFTypeRef {
    // SAFETY: `info` is the leaked Box<Ctx> that outlives the tap.
    let ctx = unsafe { &*(info as *const Ctx) };
    match catch_unwind(AssertUnwindSafe(|| handle(ctx, ty, event))) {
        Ok(true) => null_mut(),
        _ => event,
    }
}

struct Started {
    runloop: usize,
    active: bool,
}

const RL_FINISHED: i32 = 1;
const HID_STATE: i32 = 1;

struct Tap {
    port: CFTypeRef,
    src: CFTypeRef,
}

struct MacOs {
    ctx: *mut Ctx,
    want_swallow: bool,
    rl: CFTypeRef,
    tap: Option<Tap>,
    active: bool,
    suspect_keys: Vec<&'static str>,
    suspect_mouse: bool,
    live: Arc<LiveInfo>,
}

impl MacOs {
    fn engine(&self) -> &Engine {
        // SAFETY: `ctx` lives until the tap thread ends, which is after this struct is dropped.
        unsafe { &(*self.ctx).engine }
    }

    fn port(&self) -> CFTypeRef {
        self.tap.as_ref().map_or(null_mut(), |t| t.port)
    }
}

fn os_key_down(code: &'static str) -> bool {
    match crate::keys::to_mac_vk(code) {
        // SAFETY: a state query on the HID system source takes plain integers.
        Some(vk) => unsafe { CGEventSourceKeyState(HID_STATE, vk) },
        // SAFETY: a state query on the HID system source takes plain integers.
        None => (0u16..128).any(|vk| unsafe { CGEventSourceKeyState(HID_STATE, vk) }),
    }
}

fn os_mouse_down() -> bool {
    // SAFETY: a state query on the HID system source takes plain integers.
    (2u32..16).any(|b| unsafe { CGEventSourceButtonState(HID_STATE, b) })
}

impl TapOs for MacOs {
    fn permitted(&self) -> bool {
        // SAFETY: argument-free permission call.
        unsafe { CGPreflightListenEventAccess() }
    }

    fn create(&mut self) -> bool {
        let mask: u64 = (1 << LEFT_DOWN)
            | (1 << KEY_DOWN)
            | (1 << KEY_UP)
            | (1 << FLAGS_CHANGED)
            | (1 << OTHER_DOWN)
            | (1 << OTHER_UP);
        let ctx = self.ctx;
        // SAFETY: the callback and `ctx` outlive the tap; they are freed only after the tap is destroyed.
        let make = |active: bool| unsafe {
            CGEventTapCreate(
                0,
                0,
                if active { 0 } else { 1 },
                mask,
                callback,
                ctx as *mut c_void,
            )
        };
        // SAFETY: argument-free permission call.
        let mut active = self.want_swallow && unsafe { AXIsProcessTrusted() };
        let mut port = make(active);
        if port.is_null() && active {
            active = false;
            port = make(false);
        }
        if port.is_null() {
            return false;
        }
        // SAFETY: `port` and `ctx` are valid; the source and the run loop belong to this hook thread.
        unsafe {
            let src = CFMachPortCreateRunLoopSource(null_mut(), port, 0);
            if src.is_null() {
                CFMachPortInvalidate(port);
                CFRelease(port);
                return false;
            }
            (*ctx).tap.store(port, Ordering::Release);
            let held = mods_from_flags(CGEventSourceFlagsState(HID_STATE));
            (*ctx).last_mods.store(pack(held), Ordering::Relaxed);
            (*ctx).engine.baseline_mods(held);
            CFRunLoopAddSource(self.rl, src, kCFRunLoopCommonModes);
            CGEventTapEnable(port, true);
            self.tap = Some(Tap { port, src });
        }
        if self.want_swallow && !active && self.live.current().is_none_or(|i| i.swallow_capable) {
            tracing::warn!("input: event tap is listen-only now (Accessibility is not granted): swallowing binds leak their keys");
        }
        self.live.publish(true, active);
        self.active = active;
        self.suspect_keys.clear();
        self.suspect_mouse = false;
        true
    }

    fn destroy(&mut self) {
        self.live.publish(false, false);
        let Some(t) = self.tap.take() else { return };
        // SAFETY: `tap`, `src` and `rl` were created by `create` and are released exactly once here.
        unsafe {
            (*self.ctx).tap.store(null_mut(), Ordering::Release);
            CGEventTapEnable(t.port, false);
            CFRunLoopRemoveSource(self.rl, t.src, kCFRunLoopCommonModes);
            CFMachPortInvalidate(t.port);
            CFRelease(t.src);
            CFRelease(t.port);
        }
    }

    fn enable(&mut self) {
        let p = self.port();
        if !p.is_null() {
            // SAFETY: `p` is the live tap port.
            unsafe { CGEventTapEnable(p, true) };
        }
    }

    fn reset_held(&mut self) {
        // SAFETY: `ctx` is the leaked Box that lives until the hook thread frees it after `destroy`.
        unsafe { (*self.ctx).last_mods.store(0, Ordering::Relaxed) };
        self.engine().on_raw(Raw::Reset);
    }

    fn lost(&mut self) {
        self.engine().lost();
    }

    fn sample(&mut self) -> OsSample {
        let port = self.port();
        // SAFETY: `ctx` is the leaked Box that lives until the hook thread frees it after `destroy`.
        let tracked = unsafe { (*self.ctx).last_mods.load(Ordering::Relaxed) };
        // SAFETY: a state query on the HID system source takes plain integers.
        let actual = pack(mods_from_flags(unsafe { CGEventSourceFlagsState(HID_STATE) }));
        OsSample {
            // SAFETY: `port` is checked non-null and is the live tap port.
            port_valid: !port.is_null() && unsafe { CFMachPortIsValid(port) },
            // SAFETY: `port` is checked non-null and is the live tap port.
            tap_enabled: !port.is_null() && unsafe { CGEventTapIsEnabled(port) },
            mods_tracked: tracked,
            mods_actual: actual,
        }
    }

    fn release_stale(&mut self, immediate: bool) {
        let resync = take_resync();
        let immediate = immediate || resync;
        let (keys, mouse) = self.engine().held();
        let stale = confirm_stale(&mut self.suspect_keys, &keys, os_key_down, immediate);
        let mouse_stale = if mouse > 0 && !os_mouse_down() {
            let was = std::mem::replace(&mut self.suspect_mouse, true);
            was || immediate
        } else {
            self.suspect_mouse = false;
            false
        };
        if mouse_stale {
            self.suspect_mouse = false;
        }
        if !stale.is_empty() || mouse_stale {
            tracing::info!(
                keys = stale.len(),
                mouse = mouse_stale,
                "input: released keys/buttons whose up event was lost"
            );
            self.engine().release_stale(&stale, mouse_stale);
        }
    }
}

fn tap_thread(
    engine: Arc<Engine>,
    want_swallow: bool,
    stop: Arc<AtomicBool>,
    live: Arc<LiveInfo>,
    tx: mpsc::Sender<Result<Started, String>>,
) {
    let ctx = Box::into_raw(Box::new(Ctx {
        engine,
        tap: AtomicPtr::new(null_mut()),
        last_mods: AtomicU8::new(0),
    }));
    // SAFETY: the current run loop is retained so the stop closure can wake it from another thread.
    let rl = unsafe { CFRetain(CFRunLoopGetCurrent()) };
    // SAFETY: `rl` is a valid run loop; this is the second retain, released on the failure and exit paths.
    unsafe { CFRetain(rl) };
    let mut os = MacOs {
        ctx,
        want_swallow,
        rl,
        tap: None,
        active: false,
        suspect_keys: vec![],
        suspect_mouse: false,
        live,
    };
    if !os.create() {
        let _ = tx.send(Err("CGEventTapCreate returned null".into()));
        // SAFETY: `ctx` came from `Box::into_raw` and no tap exists, so nothing else uses it.
        drop(unsafe { Box::from_raw(ctx) });
        // SAFETY: `rl` holds two retains taken above.
        unsafe {
            CFRelease(rl);
            CFRelease(rl);
        }
        return;
    }
    let _ = tx.send(Ok(Started {
        runloop: rl as usize,
        active: os.active,
    }));
    let epoch = Instant::now();
    let mut sup = Supervisor::started(os);
    let mut last_clocks = mach_clocks_ns();
    while !stop.load(Ordering::Acquire) {
        let res = if sup.is_up() {
            // SAFETY: plain run-loop call on the thread's own run loop.
            unsafe { CFRunLoopRunInMode(kCFRunLoopDefaultMode, 1.0, false) }
        } else {
            std::thread::sleep(Duration::from_millis(250));
            0
        };
        if stop.load(Ordering::Acquire) {
            break;
        }
        let clocks = mach_clocks_ns();
        let slept = Duration::from_nanos(
            (clocks.0.saturating_sub(last_clocks.0)).saturating_sub(clocks.1.saturating_sub(last_clocks.1)),
        );
        last_clocks = clocks;
        let now = epoch.elapsed();
        let r = catch_unwind(AssertUnwindSafe(|| sup.tick(now, slept, res == RL_FINISHED)));
        if r.is_err() {
            tracing::error!("input: event tap health check panicked, re-creating the tap");
            sup.os.destroy();
            let _ = sup.tick(now, WAKE_GAP, true);
        }
    }
    sup.os.destroy();
    // SAFETY: the tap is destroyed, so `rl` (two retains) and `ctx` (from `Box::into_raw`) are released exactly once.
    unsafe {
        CFRelease(rl);
        drop(Box::from_raw(ctx));
    }
}

pub fn start(engine: Arc<Engine>, want_swallow: bool) -> Result<(HookHandle, HookInfo), HookError> {
    // SAFETY: argument-free permission call.
    if !unsafe { CGPreflightListenEventAccess() } {
        return Err(HookError::Permission(PermKind::InputMonitoring));
    }
    let (tx, rx) = mpsc::channel();
    let stop_flag = Arc::new(AtomicBool::new(false));
    let thread_stop = stop_flag.clone();
    let live = Arc::new(LiveInfo::new(false, false));
    let thread_live = live.clone();
    let join = std::thread::Builder::new()
        .name("lowk-input-tap".into())
        .spawn(move || tap_thread(engine, want_swallow, thread_stop, thread_live, tx))
        .map_err(|e| HookError::Failed(e.to_string()))?;
    let started = match rx.recv_timeout(Duration::from_secs(5)) {
        Ok(Ok(s)) => s,
        Ok(Err(e)) => return Err(HookError::Failed(e)),
        Err(_) => return Err(HookError::Failed("event tap thread did not start".into())),
    };
    let rl = started.runloop;
    let stop = Box::new(move || {
        stop_flag.store(true, Ordering::Release);
        for _ in 0..400 {
            if join.is_finished() {
                break;
            }
            // SAFETY: `rl` is retained until the stop closure is dropped.
            unsafe { CFRunLoopStop(rl as CFTypeRef) };
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = join.join();
        // SAFETY: balances the reference taken for this closure on the tap thread.
        unsafe { CFRelease(rl as CFTypeRef) };
    });
    Ok((
        HookHandle::new(stop).with_live(live),
        HookInfo {
            swallow_capable: started.active,
        },
    ))
}

pub fn permissions() -> PermSnapshot {
    PermSnapshot {
        // SAFETY: argument-free permission call.
        input_monitoring: Some(unsafe { CGPreflightListenEventAccess() }),
        // SAFETY: argument-free permission call.
        accessibility: Some(unsafe { AXIsProcessTrusted() }),
    }
}

pub fn request_input_monitoring() -> bool {
    // SAFETY: argument-free permission call.
    unsafe { CGRequestListenEventAccess() }
}

pub fn request_accessibility() -> bool {
    // SAFETY: argument-free permission call.
    unsafe { AXIsProcessTrusted() }
}

pub fn wake() {}
pub fn cursor_position() -> (f64, f64) {
    // SAFETY: a null-source event carries the current mouse location (top-left origin).
    unsafe {
        let e = CGEventCreate(null_mut());
        if e.is_null() {
            return (0.0, 0.0);
        }
        let p = CGEventGetLocation(e);
        CFRelease(e);
        (p.x, p.y)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_left_click_reaches_the_typing_follower() {
        let (tx, _binds) = mpsc::channel();
        let engine = Arc::new(Engine::new(tx));
        let (tx, typed) = mpsc::channel();
        engine.watch_typing(Some(tx));
        let ctx = Ctx {
            engine,
            tap: AtomicPtr::new(null_mut()),
            last_mods: AtomicU8::new(0),
        };
        assert!(!handle(&ctx, 1, null_mut()), "a click is never swallowed");
        assert_eq!(typed.try_recv(), Ok(crate::Typed::Click));
    }
}
