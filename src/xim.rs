//! Minimal Xlib keyboard + XIM bridge for the settings window.
//!
//! `x11rb` owns the window, pointer, HUD, and tray. For real text input (UTF-8,
//! dead keys, clipboard, and XIM input methods such as mozc/fcitx/ibus) the
//! settings window keeps a second `libX11` Display selected for key events and
//! an XIM input context (`XIMPreeditNothing | XIMStatusNothing`). If no IM server
//! is available, the same connection still provides `XLookupString`/keysym
//! fallback for normal typing.

use std::ffi::{c_char, c_int, c_long, c_uint, c_ulong, c_void};
use std::os::fd::RawFd;
use std::ptr;

#[repr(C)]
pub struct XlibDisplay {
    _private: [u8; 0],
}
#[repr(C)]
pub struct XlibIm {
    _private: [u8; 0],
}
#[repr(C)]
pub struct XlibIc {
    _private: [u8; 0],
}

#[repr(C, align(8))]
struct XEvent([u64; 24]);

#[repr(C)]
struct XKeyEvent {
    type_: c_int,
    serial: c_ulong,
    send_event: c_int,
    display: *mut XlibDisplay,
    window: c_ulong,
    root: c_ulong,
    subwindow: c_ulong,
    time: c_ulong,
    x: c_int,
    y: c_int,
    x_root: c_int,
    y_root: c_int,
    state: c_uint,
    keycode: c_uint,
    same_screen: c_int,
}

const KEY_PRESS: c_int = 2;
const KEY_RELEASE: c_int = 3;
const KEY_PRESS_MASK: c_long = 1 << 0;
const KEY_RELEASE_MASK: c_long = 1 << 1;
const X_LOOKUP_KEY_SYM: c_int = 1;
const X_LOOKUP_CHARS: c_int = 2;
const X_LOOKUP_BOTH: c_int = 4;
const X_BUFFER_OVERFLOW: c_int = -1;
const XIM_PREEDIT_NOTHING: c_ulong = 0x0008;
const XIM_STATUS_NOTHING: c_ulong = 0x0400;

#[link(name = "X11")]
unsafe extern "C" {
    fn XOpenDisplay(name: *const c_char) -> *mut XlibDisplay;
    fn XCloseDisplay(display: *mut XlibDisplay) -> c_int;
    fn XConnectionNumber(display: *mut XlibDisplay) -> c_int;
    fn XSetLocaleModifiers(modifiers: *const c_char) -> *mut c_char;
    fn XOpenIM(
        display: *mut XlibDisplay,
        rdb: *mut c_void,
        res_name: *mut c_char,
        res_class: *mut c_char,
    ) -> *mut XlibIm;
    fn XCloseIM(im: *mut XlibIm) -> c_int;
    fn XCreateIC(im: *mut XlibIm, ...) -> *mut XlibIc;
    fn XDestroyIC(ic: *mut XlibIc);
    fn XSetICFocus(ic: *mut XlibIc);
    fn XUnsetICFocus(ic: *mut XlibIc);
    fn XSelectInput(display: *mut XlibDisplay, window: c_ulong, mask: c_long) -> c_int;
    fn XSync(display: *mut XlibDisplay, discard: c_int) -> c_int;
    fn XFlush(display: *mut XlibDisplay) -> c_int;
    fn XPending(display: *mut XlibDisplay) -> c_int;
    fn XNextEvent(display: *mut XlibDisplay, event: *mut XEvent) -> c_int;
    fn XFilterEvent(event: *mut XEvent, window: c_ulong) -> c_int;
    fn XLookupString(
        event: *mut XKeyEvent,
        buffer: *mut c_char,
        bytes_buffer: c_int,
        keysym_return: *mut c_ulong,
        compose_status: *mut c_void,
    ) -> c_int;
    fn XLookupKeysym(event: *mut XKeyEvent, index: c_int) -> c_ulong;
    fn Xutf8LookupString(
        ic: *mut XlibIc,
        event: *mut XKeyEvent,
        buffer: *mut c_char,
        bytes_buffer: c_int,
        keysym_return: *mut c_ulong,
        status_return: *mut c_int,
    ) -> c_int;
}

/// One raw keyboard event after XIM filtering/lookup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyInput {
    pub press: bool,
    pub keysym: u32,
    pub text: String,
    pub state: u32,
}

pub struct XimClient {
    display: *mut XlibDisplay,
    im: *mut XlibIm,
    ic: *mut XlibIc,
    window: c_ulong,
    consumed_keycode: Option<u32>,
}

impl XimClient {
    pub fn open() -> Option<Self> {
        unsafe {
            // XIM needs the user's locale/locale modifiers (e.g. XMODIFIERS=@im=fcitx).
            libc::setlocale(libc::LC_ALL, c"".as_ptr());
            XSetLocaleModifiers(c"".as_ptr());
            let display = XOpenDisplay(ptr::null());
            if display.is_null() {
                return None;
            }
            let im = XOpenIM(display, ptr::null_mut(), ptr::null_mut(), ptr::null_mut());
            Some(Self {
                display,
                im,
                ic: ptr::null_mut(),
                window: 0,
                consumed_keycode: None,
            })
        }
    }

    pub fn fd(&self) -> RawFd {
        unsafe { XConnectionNumber(self.display) as RawFd }
    }

    pub fn attach(&mut self, window: u32) {
        self.window = c_ulong::from(window);
        unsafe {
            XSelectInput(self.display, self.window, KEY_PRESS_MASK | KEY_RELEASE_MASK);
            if !self.im.is_null() {
                let ic = XCreateIC(
                    self.im,
                    c"inputStyle".as_ptr(),
                    XIM_PREEDIT_NOTHING | XIM_STATUS_NOTHING,
                    c"clientWindow".as_ptr(),
                    self.window,
                    c"focusWindow".as_ptr(),
                    self.window,
                    ptr::null::<c_char>(),
                );
                if !ic.is_null() {
                    self.ic = ic;
                    XSetICFocus(ic);
                }
            }
            XSync(self.display, 0);
        }
    }

    pub fn set_focus(&mut self, focused: bool) {
        if self.ic.is_null() {
            return;
        }
        unsafe {
            if focused {
                XSetICFocus(self.ic);
            } else {
                XUnsetICFocus(self.ic);
            }
            XFlush(self.display);
        }
    }

    pub fn drain_keys(&mut self) -> Vec<KeyInput> {
        let mut out = Vec::new();
        unsafe {
            while XPending(self.display) > 0 {
                let mut event = XEvent([0; 24]);
                XNextEvent(self.display, &mut event);
                let filtered = XFilterEvent(&mut event, self.window) != 0;
                let key_ptr = (&mut event as *mut XEvent).cast::<XKeyEvent>();
                let event_type = (*key_ptr).type_;
                if event_type != KEY_PRESS && event_type != KEY_RELEASE {
                    continue;
                }
                let keycode = (*key_ptr).keycode;
                let press = event_type == KEY_PRESS;
                if filtered {
                    if press {
                        self.consumed_keycode = Some(keycode);
                    } else if self.consumed_keycode == Some(keycode) {
                        self.consumed_keycode = None;
                    }
                    continue;
                }
                if !press && self.consumed_keycode == Some(keycode) {
                    self.consumed_keycode = None;
                    continue;
                }
                let state = (*key_ptr).state;
                let mut keysym: c_ulong = 0;
                let mut text = String::new();
                if press {
                    let mut status: c_int = 0;
                    let mut buffer = vec![0u8; 256];
                    let mut len = if self.ic.is_null() {
                        let n = XLookupString(
                            key_ptr,
                            buffer.as_mut_ptr().cast::<c_char>(),
                            buffer.len() as c_int,
                            &mut keysym,
                            ptr::null_mut(),
                        );
                        status = if n > 0 {
                            X_LOOKUP_CHARS
                        } else {
                            X_LOOKUP_KEY_SYM
                        };
                        n
                    } else {
                        Xutf8LookupString(
                            self.ic,
                            key_ptr,
                            buffer.as_mut_ptr().cast::<c_char>(),
                            buffer.len() as c_int,
                            &mut keysym,
                            &mut status,
                        )
                    };
                    if len == X_BUFFER_OVERFLOW {
                        let needed = (-len).max(0) as usize;
                        buffer.resize(needed, 0);
                        len = if self.ic.is_null() {
                            XLookupString(
                                key_ptr,
                                buffer.as_mut_ptr().cast::<c_char>(),
                                buffer.len() as c_int,
                                &mut keysym,
                                ptr::null_mut(),
                            )
                        } else {
                            Xutf8LookupString(
                                self.ic,
                                key_ptr,
                                buffer.as_mut_ptr().cast::<c_char>(),
                                buffer.len() as c_int,
                                &mut keysym,
                                &mut status,
                            )
                        };
                    }
                    if len > 0 && (status & (X_LOOKUP_CHARS | X_LOOKUP_BOTH)) != 0 {
                        let bytes = &buffer[..len as usize];
                        let bytes = bytes.strip_suffix(&[0]).unwrap_or(bytes);
                        text = String::from_utf8_lossy(bytes).into_owned();
                    }
                } else {
                    keysym = XLookupKeysym(key_ptr, 0);
                }
                if keysym == 0 && text.is_empty() {
                    continue;
                }
                out.push(KeyInput {
                    press,
                    keysym: keysym as u32,
                    text,
                    state,
                });
            }
        }
        out
    }
}

impl Drop for XimClient {
    fn drop(&mut self) {
        unsafe {
            if !self.ic.is_null() {
                XDestroyIC(self.ic);
            }
            if !self.im.is_null() {
                XCloseIM(self.im);
            }
            if !self.display.is_null() {
                XCloseDisplay(self.display);
            }
        }
    }
}
