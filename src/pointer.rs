//! Optional X11 pointer confinement while configured gestures/axes are active.

use x11rb::connection::Connection;
use x11rb::protocol::xproto::{
    ConnectionExt as _, CreateWindowAux, EventMask, GrabMode, GrabStatus, Window, WindowClass,
};
use x11rb::rust_connection::RustConnection;

/// Grabs and confines the pointer to a 1x1 window at its current position.
/// Never touches the touchpad device; this only freezes X11 pointer motion.
pub struct PointerLock {
    conn: RustConnection,
    root: Window,
    confine: Option<Window>,
    wanted: bool,
    warned: bool,
}

impl PointerLock {
    pub fn new() -> Result<Self, String> {
        let (conn, screen_num) =
            RustConnection::connect(None).map_err(|e| format!("connect X11: {e}"))?;
        let root = conn
            .setup()
            .roots
            .get(screen_num)
            .ok_or_else(|| format!("X11 screen {screen_num} missing"))?
            .root;
        Ok(Self {
            conn,
            root,
            confine: None,
            wanted: false,
            warned: false,
        })
    }

    pub fn is_locked(&self) -> bool {
        self.confine.is_some()
    }

    /// Idempotently request or release the lock. A failed grab is not retried
    /// until the next lock episode (want goes false then true again).
    pub fn set_locked(&mut self, want: bool, verbose: bool) {
        if self.wanted == want {
            return;
        }
        self.wanted = want;
        if !want {
            self.release();
            return;
        }
        match self.grab() {
            Ok(()) => {
                self.warned = false;
                if verbose {
                    eprintln!("touchpad-toolkit: pointer locked");
                }
            }
            Err(e) => {
                self.release();
                if !self.warned || verbose {
                    eprintln!("touchpad-toolkit: pointer lock unavailable: {e}");
                    self.warned = true;
                }
            }
        }
    }

    fn grab(&mut self) -> Result<(), String> {
        let qp = self
            .conn
            .query_pointer(self.root)
            .map_err(|e| format!("query pointer: {e}"))?
            .reply()
            .map_err(|e| format!("query pointer reply: {e}"))?;
        let win = self
            .conn
            .generate_id()
            .map_err(|e| format!("pointer window id: {e}"))?;
        let aux = CreateWindowAux::new()
            .override_redirect(1u32)
            .event_mask(EventMask::NO_EVENT);
        self.conn
            .create_window(
                0,
                win,
                self.root,
                qp.root_x,
                qp.root_y,
                1,
                1,
                0,
                WindowClass::INPUT_ONLY,
                x11rb::COPY_FROM_PARENT,
                &aux,
            )
            .map_err(|e| format!("create confine window: {e}"))?
            .check()
            .map_err(|e| format!("create confine window check: {e}"))?;
        if let Err(e) = self
            .conn
            .map_window(win)
            .map_err(|e| format!("map confine window: {e}"))
            .and_then(|c| {
                c.check()
                    .map_err(|e| format!("map confine window check: {e}"))
            })
        {
            let _ = self.conn.destroy_window(win);
            let _ = self.conn.flush();
            return Err(e);
        }
        let status = self
            .conn
            .grab_pointer(
                false,
                win,
                EventMask::NO_EVENT,
                GrabMode::ASYNC,
                GrabMode::ASYNC,
                win,
                x11rb::NONE,
                x11rb::CURRENT_TIME,
            )
            .map_err(|e| format!("grab pointer: {e}"))?
            .reply()
            .map_err(|e| format!("grab pointer reply: {e}"))?
            .status;
        if status != GrabStatus::SUCCESS {
            let _ = self.conn.destroy_window(win);
            let _ = self.conn.flush();
            return Err(format!("XGrabPointer status {status:?}"));
        }
        self.confine = Some(win);
        Ok(())
    }

    fn release(&mut self) {
        if let Some(win) = self.confine.take() {
            let _ = self.conn.ungrab_pointer(x11rb::CURRENT_TIME);
            let _ = self.conn.destroy_window(win);
            let _ = self.conn.flush();
        }
    }
}

impl Drop for PointerLock {
    fn drop(&mut self) {
        self.wanted = false;
        self.release();
    }
}
