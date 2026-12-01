//! Remembers only an OS window/process identity, never the other app's content.
use std::sync::Mutex;
static PREVIOUS: Mutex<Option<platform::Target>> = Mutex::new(None);
pub fn remember() {
    if let Ok(mut saved) = PREVIOUS.lock() {
        *saved = platform::capture();
    }
}
pub fn forget() {
    if let Ok(mut saved) = PREVIOUS.lock() {
        *saved = None;
    }
}
pub fn restore() {
    if let Ok(mut saved) = PREVIOUS.lock() {
        if let Some(target) = saved.take() {
            platform::restore(target);
        }
    }
}

#[cfg(target_os = "macos")]
mod platform {
    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct Target {
        high: u32,
        low: u32,
    }
    // HIServices Process Manager APIs do not need Accessibility or Apple Events permission.
    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn GetFrontProcess(target: *mut Target) -> i16;
        fn SetFrontProcess(target: *const Target) -> i16;
    }
    pub fn capture() -> Option<Target> {
        let mut t = Target { high: 0, low: 0 };
        (unsafe { GetFrontProcess(&mut t) } == 0).then_some(t)
    }
    pub fn restore(t: Target) {
        unsafe {
            SetFrontProcess(&t);
        }
    }
}
#[cfg(target_os = "windows")]
mod platform {
    pub type Target = isize;
    #[link(name = "user32")]
    extern "system" {
        fn GetForegroundWindow() -> isize;
        fn SetForegroundWindow(window: isize) -> i32;
        fn IsWindow(window: isize) -> i32;
    }
    pub fn capture() -> Option<Target> {
        let w = unsafe { GetForegroundWindow() };
        (w != 0).then_some(w)
    }
    pub fn restore(w: Target) {
        unsafe {
            if IsWindow(w) != 0 {
                SetForegroundWindow(w);
            }
        }
    }
}
#[cfg(target_os = "linux")]
mod platform {
    use std::ffi::{c_char, c_int, c_long, c_ulong, c_void};
    pub type Target = c_ulong;
    #[repr(C)]
    struct ClientMessage {
        kind: c_int,
        serial: c_ulong,
        send_event: c_int,
        display: *mut c_void,
        window: c_ulong,
        message_type: c_ulong,
        format: c_int,
        data: [c_long; 5],
    }
    #[repr(C)]
    union Event {
        message: std::mem::ManuallyDrop<ClientMessage>,
        pad: [c_long; 24],
    }
    #[link(name = "X11")]
    extern "C" {
        fn XOpenDisplay(name: *const c_char) -> *mut c_void;
        fn XCloseDisplay(display: *mut c_void) -> c_int;
        fn XDefaultRootWindow(display: *mut c_void) -> c_ulong;
        fn XInternAtom(display: *mut c_void, name: *const c_char, only: c_int) -> c_ulong;
        fn XGetWindowProperty(
            display: *mut c_void,
            window: c_ulong,
            property: c_ulong,
            offset: c_long,
            length: c_long,
            delete: c_int,
            requested: c_ulong,
            actual: *mut c_ulong,
            format: *mut c_int,
            count: *mut c_ulong,
            remaining: *mut c_ulong,
            data: *mut *mut u8,
        ) -> c_int;
        fn XFree(data: *mut c_void) -> c_int;
        fn XSendEvent(
            display: *mut c_void,
            window: c_ulong,
            propagate: c_int,
            mask: c_long,
            event: *mut Event,
        ) -> c_int;
        fn XFlush(display: *mut c_void) -> c_int;
    }
    pub fn capture() -> Option<Target> {
        unsafe {
            // Wayland does not expose another app's activation token. X11/XWayland only.
            let d = XOpenDisplay(std::ptr::null());
            if d.is_null() {
                return None;
            }
            let root = XDefaultRootWindow(d);
            let atom = XInternAtom(d, c"_NET_ACTIVE_WINDOW".as_ptr(), 0);
            let (mut actual, mut format, mut count, mut remaining, mut data) =
                (0, 0, 0, 0, std::ptr::null_mut());
            let status = XGetWindowProperty(
                d,
                root,
                atom,
                0,
                1,
                0,
                33,
                &mut actual,
                &mut format,
                &mut count,
                &mut remaining,
                &mut data,
            );
            let result =
                if status == 0 && actual == 33 && format == 32 && count == 1 && !data.is_null() {
                    let w = *(data as *const c_ulong);
                    (w != 0).then_some(w)
                } else {
                    None
                };
            if !data.is_null() {
                XFree(data.cast());
            }
            XCloseDisplay(d);
            result
        }
    }
    pub fn restore(w: Target) {
        unsafe {
            let d = XOpenDisplay(std::ptr::null());
            if d.is_null() {
                return;
            }
            let root = XDefaultRootWindow(d);
            let atom = XInternAtom(d, c"_NET_ACTIVE_WINDOW".as_ptr(), 0);
            // Ask the WM, rather than forcing focus to a potentially destroyed X window.
            let mut e = Event {
                message: std::mem::ManuallyDrop::new(ClientMessage {
                    kind: 33,
                    serial: 0,
                    send_event: 1,
                    display: d,
                    window: w,
                    message_type: atom,
                    format: 32,
                    data: [2, 0, 0, 0, 0],
                }),
            };
            XSendEvent(d, root, 0, (1 << 20) | (1 << 19), &mut e);
            XFlush(d);
            XCloseDisplay(d);
        }
    }
}
#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
mod platform {
    pub type Target = ();
    pub fn capture() -> Option<Target> {
        None
    }
    pub fn restore(_: Target) {}
}
