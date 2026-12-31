use crate::backend::{unavailable, Readback, WindowBackend};
use crate::mode::Interaction;
use crate::policy::WindowPolicy;
use crate::RawWindow;
use lowk_types::{Rect, Result};
use parking_lot::Mutex;
use raw_window_handle::RawWindowHandle;
use std::ffi::c_void;
use std::sync::{Arc, OnceLock};
use windows::core::BOOL;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateRectRgn, DeleteObject, EnumDisplayMonitors, GetMonitorInfoW, SetWindowRgn, HDC, HMONITOR,
    MONITORINFO,
};
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Accessibility::{SetWinEventHook, HWINEVENTHOOK};
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::*;

struct Win {
    hwnd: isize,
    prev_fg: Mutex<isize>,
    style: Mutex<Interaction>,
    spare: Mutex<Spare>,
}

#[derive(Clone, Copy, Default)]
struct Spare {
    above: i32,
    below: i32,
}

fn h(v: isize) -> HWND {
    HWND(v as *mut c_void)
}

pub fn make_backend(w: &RawWindow) -> Result<Arc<dyn WindowBackend>> {
    match w.handle() {
        RawWindowHandle::Win32(hh) => Ok(Arc::new(Win {
            hwnd: hh.hwnd.get(),
            prev_fg: Mutex::new(0),
            style: Mutex::new(Interaction::Passive),
            spare: Mutex::default(),
        })),
        _ => Err(unavailable("not a Win32 window handle")),
    }
}

impl Win {
    fn hwnd(&self) -> HWND {
        h(self.hwnd)
    }

    fn outer(&self) -> RECT {
        let mut r = RECT::default();
        // SAFETY: valid HWND, valid out pointer.
        unsafe {
            let _ = GetWindowRect(self.hwnd(), &mut r);
        }
        r
    }

    fn ex(&self) -> isize {
        // SAFETY: valid HWND owned by the toolkit.
        unsafe { GetWindowLongPtrW(self.hwnd(), GWL_EXSTYLE) }
    }

    fn set_ex(&self, ex: isize) {
        // SAFETY: as above; FRAMECHANGED makes the style change take effect.
        unsafe {
            SetWindowLongPtrW(self.hwnd(), GWL_EXSTYLE, ex);
            let _ = SetWindowPos(
                self.hwnd(),
                None,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
    }

    fn drop_caption(&self) {
        // SAFETY: valid HWND.
        let style = unsafe { GetWindowLongPtrW(self.hwnd(), GWL_STYLE) };
        let bare = (style & !((WS_CAPTION.0 | WS_SYSMENU.0) as isize)) | WS_POPUP.0 as isize;
        if bare != style {
            // OS: a window with a region gets its caption painted by DefWindowProc on activation https://learn.microsoft.com/windows/win32/winmsg/wm-ncactivate
            // SAFETY: valid HWND.
            unsafe { SetWindowLongPtrW(self.hwnd(), GWL_STYLE, bare) };
            self.set_ex(self.ex());
        }
    }

    fn topmost(&self) {
        // SAFETY: valid HWND.
        unsafe {
            let _ = SetWindowPos(
                self.hwnd(),
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }

    fn read_affinity(&self) -> Option<u32> {
        let mut got: u32 = 0xdead;
        // SAFETY: valid HWND, valid out pointer.
        unsafe { GetWindowDisplayAffinity(self.hwnd(), &mut got).ok().map(|_| got) }
    }

    fn readback(&self, p: &WindowPolicy, set: &str) -> Readback {
        let aff = self.read_affinity();
        let known = match aff {
            Some(a) if a == WDA_EXCLUDEFROMCAPTURE.0 => Some(true),
            Some(a) if a == WDA_NONE.0 => Some(false),
            _ => None,
        };
        Readback {
            capture_excluded: known.unwrap_or(!p.capture_excluded),
            window_server_excluded: None,
            detail: format!(
                "{set} affinity={aff:?} want_excluded={} exstyle=0x{:x}",
                p.capture_excluded,
                self.ex()
            ),
        }
    }

    fn set_interaction_inner(&self, i: Interaction) -> Result<()> {
        // SAFETY: valid HWNDs; all calls on the UI thread.
        unsafe {
            match i {
                Interaction::Interactive => {
                    *self.prev_fg.lock() = GetForegroundWindow().0 as isize;
                    self.set_ex(self.ex() & !((WS_EX_NOACTIVATE.0 | WS_EX_TRANSPARENT.0) as isize));
                    let _ = SetForegroundWindow(self.hwnd());
                    if GetForegroundWindow() != self.hwnd() {
                        // OS: SetForegroundWindow is refused outside a hotkey event, so borrow the foreground thread's input state https://learn.microsoft.com/windows/win32/api/winuser/nf-winuser-setforegroundwindow
                        let fg = GetForegroundWindow();
                        let fg_thread = GetWindowThreadProcessId(fg, None);
                        let me = GetCurrentThreadId();
                        let _ = AttachThreadInput(me, fg_thread, true);
                        let _ = SetForegroundWindow(self.hwnd());
                        let _ = AttachThreadInput(me, fg_thread, false);
                    }
                    self.topmost();
                    let _ = SetFocus(Some(self.hwnd()));
                    if GetForegroundWindow() != self.hwnd() {
                        self.set_ex(self.ex() | PASSIVE_EX | WS_EX_NOACTIVATE.0 as isize);
                        return Err(unavailable("overlay could not take the foreground"));
                    }
                }
                Interaction::Hover => {
                    self.set_ex((self.ex() | WS_EX_NOACTIVATE.0 as isize) & !(WS_EX_TRANSPARENT.0 as isize));
                    self.topmost();
                }
                Interaction::Passive => {
                    self.set_ex(self.ex() | PASSIVE_EX | WS_EX_NOACTIVATE.0 as isize);
                    self.topmost();
                    let prev = h(std::mem::take(&mut *self.prev_fg.lock()));
                    if !prev.0.is_null()
                        && prev != self.hwnd()
                        && IsWindow(Some(prev)).as_bool()
                        && GetForegroundWindow() == self.hwnd()
                    {
                        let _ = SetForegroundWindow(prev);
                    }
                }
            }
        }
        Ok(())
    }
}

const STEALTH_EX: isize = (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0) as isize;
const PASSIVE_EX: isize = (WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0) as isize;

impl WindowBackend for Win {
    fn prepare(&self, policy: &WindowPolicy) -> Result<()> {
        if policy.hidden_from_switchers {
            self.drop_caption();
            let had_layered = self.ex() & WS_EX_LAYERED.0 as isize != 0;
            let ex = (self.ex() | STEALTH_EX | PASSIVE_EX) & !(WS_EX_APPWINDOW.0 as isize);
            self.set_ex(ex);
            if !had_layered {
                // SAFETY: valid HWND.
                unsafe {
                    let _ = SetLayeredWindowAttributes(self.hwnd(), Default::default(), 255, LWA_ALPHA);
                }
            }
            self.topmost();
        }
        Ok(())
    }

    fn apply(&self, policy: &WindowPolicy) -> Result<Readback> {
        let want = if policy.capture_excluded {
            WDA_EXCLUDEFROMCAPTURE
        } else {
            WDA_NONE
        };
        // SAFETY: valid HWND. The return value is checked (tao ignores it).
        let set = unsafe { SetWindowDisplayAffinity(self.hwnd(), want) };
        if policy.hidden_from_switchers {
            self.drop_caption();
            let need = if self.style.lock().no_activate() {
                STEALTH_EX
            } else {
                WS_EX_TOOLWINDOW.0 as isize
            };
            let ex = self.ex();
            if ex & need != need || ex & WS_EX_APPWINDOW.0 as isize != 0 {
                self.set_ex((ex | need) & !(WS_EX_APPWINDOW.0 as isize));
            }
            self.topmost();
        }
        if let Err(e) = &set {
            if !policy.capture_excluded {
                // OS: `WDA_EXCLUDEFROMCAPTURE` hides the window from capture while it stays visible on screen https://learn.microsoft.com/windows/win32/api/winuser/nf-winuser-setwindowdisplayaffinity
                // SAFETY: valid HWND.
                let _ = unsafe { SetWindowDisplayAffinity(self.hwnd(), WDA_EXCLUDEFROMCAPTURE) };
            }
            return Err(unavailable(format!(
                "SetWindowDisplayAffinity failed: {e} (Windows build < 19041?)"
            )));
        }
        Ok(self.readback(policy, &format!("set={set:?}")))
    }

    fn verify(&self, policy: &WindowPolicy) -> Readback {
        self.readback(policy, "verify")
    }

    fn show(&self, policy: &WindowPolicy) -> Result<()> {
        // SAFETY: valid HWND.
        unsafe {
            let _ = ShowWindow(
                self.hwnd(),
                if policy.activates {
                    SW_SHOW
                } else {
                    SW_SHOWNOACTIVATE
                },
            );
        }
        if policy.hidden_from_switchers {
            self.topmost();
        }
        Ok(())
    }

    fn hide(&self) {
        // SAFETY: valid HWND.
        unsafe {
            let _ = ShowWindow(self.hwnd(), SW_HIDE);
        }
    }

    fn is_visible(&self) -> bool {
        // SAFETY: valid HWND.
        unsafe { IsWindowVisible(self.hwnd()).as_bool() && !IsIconic(self.hwnd()).as_bool() }
    }

    fn set_interaction(&self, i: Interaction) -> Result<()> {
        let before = self.ex();
        let r = self.set_interaction_inner(i);
        *self.style.lock() = if r.is_ok() { i } else { Interaction::Passive };
        let after = self.ex();
        tracing::info!(
            ?i,
            ok = r.is_ok(),
            before = format_args!("0x{before:x}"),
            after = format_args!("0x{after:x}"),
            transparent = after & WS_EX_TRANSPARENT.0 as isize != 0,
            layered = after & WS_EX_LAYERED.0 as isize != 0,
            noactivate = after & WS_EX_NOACTIVATE.0 as isize != 0,
            // SAFETY: no preconditions.
            foreground_is_overlay = unsafe { GetForegroundWindow() } == self.hwnd(),
            "overlay extended styles"
        );
        r
    }

    fn frame(&self) -> Rect {
        let r = self.outer();
        let spare = *self.spare.lock();
        Rect {
            x: r.left as f64,
            y: (r.top + spare.above) as f64,
            w: (r.right - r.left) as f64,
            h: (r.bottom - r.top - spare.above - spare.below) as f64,
        }
    }

    fn set_origin(&self, x: f64, y: f64) {
        let above = self.spare.lock().above;
        // SAFETY: valid HWND.
        unsafe {
            let _ = SetWindowPos(
                self.hwnd(),
                None,
                x.round() as i32,
                y.round() as i32 - above,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }

    fn set_frame(&self, panel: Rect, window: Rect, clip: bool) {
        let px = |r: Rect| RECT {
            left: r.x.round() as i32,
            top: r.y.round() as i32,
            right: (r.x + r.w).round() as i32,
            bottom: (r.y + r.h).round() as i32,
        };
        let (panel, window) = (px(panel), px(window));
        let (w, h) = (window.right - window.left, window.bottom - window.top);
        let above = panel.top - window.top;
        let below = window.bottom - panel.bottom;
        *self.spare.lock() = Spare { above, below };
        // SAFETY: valid HWND; the window owns the region once SetWindowRgn accepts it.
        unsafe {
            if self.outer() != window {
                let _ = SetWindowPos(
                    self.hwnd(),
                    None,
                    window.left,
                    window.top,
                    w,
                    h,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
                let got = self.outer();
                if got != window {
                    tracing::warn!(?got, ?window, "overlay window was not placed as asked");
                }
            }
            let shape = clip.then(|| CreateRectRgn(0, above, w, h - below));
            if SetWindowRgn(self.hwnd(), shape, false) == 0 {
                tracing::warn!("overlay shape was not set");
                if let Some(shape) = shape {
                    let _ = DeleteObject(shape.into());
                }
            }
        }
    }

    fn display_frames(&self) -> Vec<Rect> {
        // SAFETY: EnumDisplayMonitors calls this with the `LPARAM` passed by `display_frames` on the same thread.
        unsafe extern "system" fn cb(m: HMONITOR, _dc: HDC, _r: *mut RECT, data: LPARAM) -> BOOL {
            // SAFETY: `data` is the `&mut Vec<Rect>` passed below.
            let out = unsafe { &mut *(data.0 as *mut Vec<Rect>) };
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            // SAFETY: valid monitor handle and struct.
            if unsafe { GetMonitorInfoW(m, &mut mi) }.as_bool() {
                let w = mi.rcWork;
                out.push(Rect {
                    x: w.left as f64,
                    y: w.top as f64,
                    w: (w.right - w.left) as f64,
                    h: (w.bottom - w.top) as f64,
                });
            }
            BOOL(1)
        }
        let mut v: Vec<Rect> = Vec::new();
        // SAFETY: callback only runs during the call; pointer is to a live local.
        unsafe {
            let _ = EnumDisplayMonitors(None, None, Some(cb), LPARAM(&mut v as *mut Vec<Rect> as isize));
        }
        v
    }

    fn is_key(&self) -> bool {
        // SAFETY: no preconditions.
        unsafe { GetForegroundWindow() == self.hwnd() }
    }
}

static ON_CHANGE: OnceLock<Arc<dyn Fn() + Send + Sync>> = OnceLock::new();

// SAFETY: the OS calls this WinEvent hook with valid arguments on the thread that installed it.
unsafe extern "system" fn win_event(
    _hook: HWINEVENTHOOK,
    _ev: u32,
    _hwnd: HWND,
    _obj: i32,
    _child: i32,
    _thr: u32,
    _time: u32,
) {
    if let Some(f) = ON_CHANGE.get() {
        f();
    }
}

static ON_DISPLAYS: OnceLock<Arc<dyn Fn() + Send + Sync>> = OnceLock::new();

unsafe extern "system" fn watch_displays(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    let work_area = msg == WM_SETTINGCHANGE && wparam.0 == SPI_SETWORKAREA.0 as usize;
    if msg == WM_DISPLAYCHANGE || work_area {
        if let Some(f) = ON_DISPLAYS.get() {
            f();
        }
    }
    // SAFETY: forwards the message unchanged to the next procedure of this window.
    unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
}

pub fn install_observers(
    overlay: &RawWindow,
    on_change: Arc<dyn Fn() + Send + Sync>,
    on_displays: Arc<dyn Fn() + Send + Sync>,
) {
    if ON_CHANGE.set(on_change).is_err() {
        return;
    }
    let _ = ON_DISPLAYS.set(on_displays);
    if let RawWindowHandle::Win32(hh) = overlay.handle() {
        // SAFETY: called on the thread that owns this permanent window; the procedure is a plain extern fn.
        let watched = unsafe { SetWindowSubclass(h(hh.hwnd.get()), Some(watch_displays), 1, 0) };
        if !watched.as_bool() {
            tracing::error!("displays are not followed");
        }
    }
    // SAFETY: out-of-context hook; callback is a plain extern fn.
    unsafe {
        let _ = SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            None,
            Some(win_event),
            0,
            0,
            WINEVENT_OUTOFCONTEXT,
        );
    }
}
