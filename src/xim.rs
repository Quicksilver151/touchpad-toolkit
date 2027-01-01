//! Minimal Xlib XIM bridge for the settings window.
//!
//! `x11rb` owns the window and delivers all input events. Key events are forwarded
//! into a tiny `libX11` XIM input context (`XIMPreeditNothing | XIMStatusNothing`,
//! `XFilterEvent`/`Xutf8LookupString`) for UTF-8/IME input such as mozc/fcitx/ibus.
//! If no input-method server is available, callers fall back to the keymap directly.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_long, c_ulong, c_void};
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
const KEY_PRESS_MASK: c_long = 1 << 0;
const KEY_RELEASE_MASK: c_long = 1 << 1;
const X_LOOKUP_KEY_SYM: c_int = 1;
const X_LOOKUP_CHARS: c_int = 2;
const X_LOOKUP_BOTH: c_int = 4;
const X_BUFFER_OVERFLOW: c_int = -1;
const XIM_PREEDIT_CALLBACKS: c_ulong = 0x0002;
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
    fn XVaCreateNestedList(dummy: c_int, ...) -> *mut c_void;
    fn XFree(data: *mut c_void) -> c_int;
}

type XimProc = unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void);

#[repr(C)]
struct XimCallback {
    client_data: *mut c_void,
    callback: Option<XimProc>,
}

#[repr(C)]
struct XimText {
    length: u16,
    feedback: *mut c_ulong,
    encoding_is_wchar: c_int,
    string: *mut c_void,
}

#[repr(C)]
struct XimPreeditDraw {
    caret: c_int,
    chg_first: c_int,
    chg_length: c_int,
    text: *mut XimText,
}

#[derive(Default)]
struct ImeState {
    preedit: String,
    pending: Option<String>,
}

thread_local! {
    static IME_STATE: RefCell<ImeState> = RefCell::new(ImeState::default());
}

unsafe extern "C" fn ime_start(_ic: *mut c_void, _client: *mut c_void, _call: *mut c_void) {
    IME_STATE.with(|state| {
        let mut state = state.borrow_mut();
        state.preedit.clear();
        state.pending = Some(String::new());
    });
}

unsafe extern "C" fn ime_done(_ic: *mut c_void, _client: *mut c_void, _call: *mut c_void) {
    IME_STATE.with(|state| {
        let mut state = state.borrow_mut();
        state.preedit.clear();
        state.pending = Some(String::new());
    });
}

unsafe extern "C" fn ime_draw(_ic: *mut c_void, _client: *mut c_void, call: *mut c_void) {
    if call.is_null() {
        return;
    }
    let draw = unsafe { &*(call.cast::<XimPreeditDraw>()) };
    let mut replacement = String::new();
    if !draw.text.is_null() {
        let text = unsafe { &*draw.text };
        if text.encoding_is_wchar != 0 {
            if !text.string.is_null() && text.length > 0 {
                let wide = unsafe {
                    std::slice::from_raw_parts(text.string.cast::<i32>(), usize::from(text.length))
                };
                replacement = wide
                    .iter()
                    .filter_map(|cp| u32::try_from(*cp).ok())
                    .filter_map(char::from_u32)
                    .collect();
            }
        } else if !text.string.is_null() && text.length > 0 {
            let bytes = unsafe {
                std::slice::from_raw_parts(text.string.cast::<u8>(), usize::from(text.length))
            };
            replacement = String::from_utf8_lossy(bytes).into_owned();
        }
    }
    IME_STATE.with(|state| {
        let mut state = state.borrow_mut();
        let mut chars: Vec<char> = state.preedit.chars().collect();
        let first = usize::try_from(draw.chg_first).unwrap_or(0);
        let length = usize::try_from(draw.chg_length).unwrap_or(0);
        let start = first.min(chars.len());
        let end = (start + length).min(chars.len());
        let replacement_chars: Vec<char> = replacement.chars().collect();
        chars.splice(start..end, replacement_chars);
        state.preedit = chars.into_iter().collect();
        state.pending = Some(state.preedit.clone());
    });
}

unsafe extern "C" fn ime_caret(_ic: *mut c_void, _client: *mut c_void, _call: *mut c_void) {}

/// One translated keyboard event after XIM filtering/lookup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyInput {
    pub press: bool,
    pub keysym: u32,
    pub text: String,
    pub state: u32,
}

unsafe fn create_ic(im: *mut XlibIm, window: c_ulong) -> Option<*mut XlibIc> {
    unsafe {
        let mut start_cb = XimCallback {
            client_data: ptr::null_mut(),
            callback: Some(ime_start),
        };
        let mut done_cb = XimCallback {
            client_data: ptr::null_mut(),
            callback: Some(ime_done),
        };
        let mut draw_cb = XimCallback {
            client_data: ptr::null_mut(),
            callback: Some(ime_draw),
        };
        let mut caret_cb = XimCallback {
            client_data: ptr::null_mut(),
            callback: Some(ime_caret),
        };
        let nested = XVaCreateNestedList(
            0,
            c"preeditStartCallback".as_ptr(),
            &mut start_cb as *mut XimCallback,
            c"preeditDoneCallback".as_ptr(),
            &mut done_cb as *mut XimCallback,
            c"preeditDrawCallback".as_ptr(),
            &mut draw_cb as *mut XimCallback,
            c"preeditCaretCallback".as_ptr(),
            &mut caret_cb as *mut XimCallback,
            ptr::null::<c_char>(),
        );
        if nested.is_null() {
            return None;
        }
        let ic = XCreateIC(
            im,
            c"inputStyle".as_ptr(),
            XIM_PREEDIT_CALLBACKS | XIM_STATUS_NOTHING,
            c"clientWindow".as_ptr(),
            window,
            c"focusWindow".as_ptr(),
            window,
            c"preeditAttributes".as_ptr(),
            nested,
            ptr::null::<c_char>(),
        );
        XFree(nested);
        if ic.is_null() { None } else { Some(ic) }
    }
}

pub struct XimClient {
    display: *mut XlibDisplay,
    im: *mut XlibIm,
    ic: *mut XlibIc,
    window: c_ulong,
    pending_state: HashMap<u32, u32>,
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
                pending_state: HashMap::new(),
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
            XSelectInput(self.display, self.window, KEY_PRESS_MASK | KEY_RELEASE_MASK);
            if !self.im.is_null() {
                let ic = create_ic(self.im, self.window).or_else(|| {
                    // Fallback style for servers without preedit callbacks.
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
                    if ic.is_null() { None } else { Some(ic) }
                });
                if let Some(ic) = ic {
                    self.ic = ic;
                    XSetICFocus(ic);
                }
            }
            XSync(self.display, 0);
        }
    }

    pub fn take_preedit(&mut self) -> Option<String> {
        IME_STATE.with(|state| state.borrow_mut().pending.take())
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

    /// Drain real Xlib events: forward keys through XIM and return the keys/commits
    /// that survive filtering. `XFilterEvent` must be called with `None` as the window
    /// argument so Xlib XIM can re-inject unfiltered keys after protocol round-trips.
    pub fn drain_keys(&mut self) -> Vec<KeyInput> {
        let mut out = Vec::new();
        unsafe {
            while XPending(self.display) > 0 {
                let mut event = XEvent([0; 24]);
                XNextEvent(self.display, &mut event);
                let key_ptr = (&mut event as *mut XEvent).cast::<XKeyEvent>();
                let event_type = (*key_ptr).type_;
                if event_type != KEY_PRESS && event_type != KEY_RELEASE {
                    let _ = XFilterEvent(&mut event, 0);
                    continue;
                }
                let press = event_type == KEY_PRESS;
                let keycode = (*key_ptr).keycode;
                let state = (*key_ptr).state;
                if press {
                    // Xlib XIM re-injects filtered KeyPress events with modifier bits
                    // cleared; remember the original state until the unfiltered event.
                    self.pending_state.insert(keycode, state);
                }
                let filtered = XFilterEvent(&mut event, 0) != 0;
                if filtered {
                    continue;
                }
                let state = if press {
                    self.pending_state.remove(&keycode).unwrap_or(state)
                } else {
                    state
                };
                if !press {
                    let keysym = XLookupKeysym(key_ptr, 0);
                    out.push(KeyInput {
                        press: false,
                        keysym: keysym as u32,
                        text: String::new(),
                        state,
                    });
                    continue;
                }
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
                let mut text = String::new();
                if len > 0 && (status & (X_LOOKUP_CHARS | X_LOOKUP_BOTH)) != 0 {
                    let bytes = &buffer[..len as usize];
                    let bytes = bytes.strip_suffix(&[0]).unwrap_or(bytes);
                    text = String::from_utf8_lossy(bytes).into_owned();
                }
                if keysym == 0 && text.is_empty() {
                    continue;
                }
                out.push(KeyInput {
                    press: true,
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
