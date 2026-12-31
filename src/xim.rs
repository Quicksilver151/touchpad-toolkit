//! Minimal Xlib XIM bridge for the settings window.
//!
//! `x11rb` owns the window and delivers all input events. Key events are forwarded
//! into a tiny `libX11` XIM input context (`XIMPreeditNothing | XIMStatusNothing`,
//! `XFilterEvent`/`Xutf8LookupString`) for UTF-8/IME input such as mozc/fcitx/ibus.
//! If no input-method server is available, callers fall back to the keymap directly.

use std::ffi::{c_char, c_int, c_ulong, c_void};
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

use std::ffi::c_uint;

const KEY_PRESS: c_int = 2;
const KEY_RELEASE: c_int = 3;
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

/// Result of forwarding a key event into XIM.
pub enum XimResult {
    /// XIM consumed the key (e.g. preedit composition); do not insert raw text.
    Consumed,
    /// XIM translated the key to a key/text event.
    Key(KeyInput),
    /// XIM/IC was available but produced no translation; caller may fall back.
    Unavailable,
}

/// One translated keyboard event after XIM filtering/lookup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyInput {
    pub press: bool,
    pub keysym: u32,
    pub text: String,
    pub state: u32,
}

/// Fields from an `x11rb` key event needed to forward it into XIM.
#[derive(Debug, Clone, Copy)]
pub struct KeyEventData {
    pub press: bool,
    pub keycode: u32,
    pub state: u32,
    pub time: u32,
    pub root: u32,
    pub event: u32,
    pub child: u32,
    pub root_x: i16,
    pub root_y: i16,
    pub event_x: i16,
    pub event_y: i16,
    pub same_screen: bool,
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

    pub fn has_input_context(&self) -> bool {
        !self.ic.is_null()
    }

    pub fn fd(&self) -> RawFd {
        unsafe { XConnectionNumber(self.display) as RawFd }
    }

    pub fn attach(&mut self, window: u32) {
        self.window = c_ulong::from(window);
        unsafe {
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

    /// Drain XIM protocol/client events on the Xlib connection (no key events are
    /// selected there; actual key events arrive through x11rb and are forwarded below).
    pub fn drain_events(&mut self) {
        unsafe {
            while XPending(self.display) > 0 {
                let mut event = XEvent([0; 24]);
                XNextEvent(self.display, &mut event);
                let _ = XFilterEvent(&mut event, self.window);
            }
        }
    }

    fn make_key_event(&self, data: &KeyEventData) -> XEvent {
        let mut event = XEvent([0; 24]);
        unsafe {
            let key = (&mut event as *mut XEvent).cast::<XKeyEvent>();
            key.write(XKeyEvent {
                type_: if data.press { KEY_PRESS } else { KEY_RELEASE },
                serial: 0,
                send_event: 0,
                display: self.display,
                window: self.window,
                root: c_ulong::from(data.root),
                subwindow: c_ulong::from(data.child),
                time: c_ulong::from(data.time),
                x: c_int::from(data.event_x),
                y: c_int::from(data.event_y),
                x_root: c_int::from(data.root_x),
                y_root: c_int::from(data.root_y),
                state: data.state,
                keycode: data.keycode,
                same_screen: i32::from(data.same_screen),
            });
        }
        event
    }

    /// Forward a key event through XIM. Returns `None` when XIM consumes the key
    /// (e.g. while composing preedit), otherwise returns the translated key/text.
    pub fn translate_key(&mut self, data: &KeyEventData) -> XimResult {
        let mut event = self.make_key_event(data);
        let filtered = unsafe { XFilterEvent(&mut event, self.window) != 0 };
        if filtered {
            if data.press {
                self.consumed_keycode = Some(data.keycode);
            } else if self.consumed_keycode == Some(data.keycode) {
                self.consumed_keycode = None;
            }
            return XimResult::Consumed;
        }
        if !data.press {
            if self.consumed_keycode == Some(data.keycode) {
                self.consumed_keycode = None;
                return XimResult::Consumed;
            }
            let key_ptr = (&mut event as *mut XEvent).cast::<XKeyEvent>();
            let keysym = unsafe { XLookupKeysym(key_ptr, 0) };
            return XimResult::Key(KeyInput {
                press: false,
                keysym: keysym as u32,
                text: String::new(),
                state: data.state,
            });
        }
        unsafe {
            let key_ptr = (&mut event as *mut XEvent).cast::<XKeyEvent>();
            let mut keysym: c_ulong = 0;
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
                len = Xutf8LookupString(
                    self.ic,
                    key_ptr,
                    buffer.as_mut_ptr().cast::<c_char>(),
                    buffer.len() as c_int,
                    &mut keysym,
                    &mut status,
                );
            }
            let mut text = String::new();
            if len > 0 && (status & (X_LOOKUP_CHARS | X_LOOKUP_BOTH)) != 0 {
                let bytes = &buffer[..len as usize];
                let bytes = bytes.strip_suffix(&[0]).unwrap_or(bytes);
                text = String::from_utf8_lossy(bytes).into_owned();
            }
            if keysym == 0 && text.is_empty() {
                return XimResult::Unavailable;
            }
            XimResult::Key(KeyInput {
                press: true,
                keysym: keysym as u32,
                text,
                state: data.state,
            })
        }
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
