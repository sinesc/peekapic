//! Bring the application window to the front and give it keyboard focus.
//!
//! On X11, `winit::Window::focus_window` silently skips the request until winit
//! has seen a `VisibilityNotify` event, which is racy right after window
//! creation. We send the EWMH `_NET_ACTIVE_WINDOW` client message directly so
//! launch and double-click from a file manager always focuses the window.

#[cfg(target_os = "linux")]
mod x11 {
    use std::ffi::{c_char, c_int, c_long, c_ulong, c_void};
    use std::ptr::null;
    use std::mem;
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

    const CLIENT_MESSAGE: c_int = 33;
    const SUBSTRUCTURE_NOTIFY: c_long = 1 << 19;
    const SUBSTRUCTURE_REDIRECT: c_long = 1 << 20;

    #[repr(C)]
    struct XClientMessageEvent {
        kind: c_int,
        pad0: c_int,
        serial: c_ulong,
        send_event: c_int,
        pad1: c_int,
        display: *mut c_void,
        window: c_ulong,
        message_type: c_ulong,
        format: c_int,
        pad2: c_int,
        data: [c_long; 5],
    }

    #[repr(C, align(8))]
    struct XEventBuf {
        bytes: [u8; 192],
    }

    #[link(name = "X11")]
    unsafe extern "C" {
        fn XOpenDisplay(name: *const c_char) -> *mut c_void;
        fn XCloseDisplay(dpy: *mut c_void) -> c_int;
        fn XDefaultRootWindow(dpy: *mut c_void) -> c_ulong;
        fn XInternAtom(dpy: *mut c_void, name: *const c_char, only_if_exists: c_int) -> c_ulong;
        fn XSetWindowBackground(dpy: *mut c_void, window: c_ulong, pixel: c_ulong) -> c_int;
        fn XSendEvent(
            dpy: *mut c_void,
            window: c_ulong,
            propagate: c_int,
            event_mask: c_long,
            event: *mut XEventBuf,
        ) -> c_int;
        fn XFlush(dpy: *mut c_void) -> c_int;
    }

    fn xlib_window(window: &winit::window::Window) -> Option<c_ulong> {
        let handle = window.window_handle().ok()?;
        match handle.as_raw() {
            RawWindowHandle::Xlib(h) => Some(h.window as c_ulong),
            _ => None,
        }
    }

    pub fn activate(window: &winit::window::Window) -> bool {
        let Some(xid) = xlib_window(window) else {
            return false;
        };
        unsafe { send_active_message(xid) };
        true
    }

    /// Paint the window black before it is mapped so no stale X11 backing
    /// store contents flash before the first frame is presented.
    pub fn set_black_background(window: &winit::window::Window) -> bool {
        let Some(xid) = xlib_window(window) else {
            return false;
        };
        unsafe {
            let dpy = XOpenDisplay(null());
            if dpy.is_null() {
                return false;
            }
            XSetWindowBackground(dpy, xid, 0);
            XFlush(dpy);
            XCloseDisplay(dpy);
        }
        true
    }

    unsafe fn send_active_message(window: c_ulong) {
        let dpy = unsafe { XOpenDisplay(null()) };
        if dpy.is_null() {
            return;
        }
        let root = unsafe { XDefaultRootWindow(dpy) };
        let atom = unsafe { XInternAtom(dpy, c"_NET_ACTIVE_WINDOW".as_ptr(), 0) };
        let mut ev: XEventBuf = unsafe { mem::zeroed() };
        let msg = ev.bytes.as_mut_ptr() as *mut XClientMessageEvent;
        unsafe {
            (*msg).kind = CLIENT_MESSAGE;
            (*msg).window = window;
            (*msg).message_type = atom;
            (*msg).format = 32;
            // Source indication 2 (pager) bypasses focus-stealing prevention.
            (*msg).data = [2, 0, 0, 0, 0];
            XSendEvent(
                dpy,
                root,
                0,
                SUBSTRUCTURE_REDIRECT | SUBSTRUCTURE_NOTIFY,
                &mut ev,
            );
            XFlush(dpy);
            XCloseDisplay(dpy);
        }
    }
}

#[cfg(target_os = "linux")]
pub fn activate(window: &winit::window::Window) {
    if !x11::activate(window) {
        window.focus_window();
    }
}

#[cfg(target_os = "linux")]
pub fn set_black_background(window: &winit::window::Window) {
    x11::set_black_background(window);
}

#[cfg(not(target_os = "linux"))]
pub fn activate(window: &winit::window::Window) {
    window.focus_window();
}

#[cfg(not(target_os = "linux"))]
pub fn set_black_background(_window: &winit::window::Window) {}
