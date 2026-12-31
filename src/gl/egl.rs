//! Minimal EGL context/window-surface wrapper around khronos-egl (X11).

use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};

use khronos_egl as egl;

static DISPLAY_USERS: AtomicUsize = AtomicUsize::new(0);

fn acquire_display(egl: &egl::Instance<egl::Static>, display: egl::Display) -> Result<(), String> {
    if DISPLAY_USERS.fetch_add(1, Ordering::SeqCst) == 0
        && let Err(error) = egl.initialize(display)
    {
        DISPLAY_USERS.fetch_sub(1, Ordering::SeqCst);
        return Err(format!("EGL initialize failed: {error}"));
    }
    Ok(())
}

fn release_display(egl: &egl::Instance<egl::Static>, display: egl::Display) {
    if DISPLAY_USERS.fetch_sub(1, Ordering::SeqCst) == 1 {
        let _ = egl.terminate(display);
    }
}

pub struct EglContext {
    egl: egl::Instance<egl::Static>,
    display: egl::Display,
    surface: egl::Surface,
    context: egl::Context,
    closed: bool,
}

impl EglContext {
    pub fn new(window_id: u32, visual_id: u32, vsync: bool) -> Result<Self, String> {
        let egl = egl::Instance::new(egl::Static);

        // X11 EGL uses the default display (same DISPLAY as the x11rb window).
        let display = unsafe { egl.get_display(egl::DEFAULT_DISPLAY) }
            .ok_or_else(|| "EGL: eglGetDisplay(EGL_DEFAULT_DISPLAY) failed".to_string())?;
        acquire_display(&egl, display)?;
        let (major, minor) = (1, 5);

        if let Err(error) = egl.bind_api(egl::OPENGL_ES_API) {
            release_display(&egl, display);
            return Err(format!("EGL bind OpenGL ES API failed: {error}"));
        }

        let config_attrs = [
            egl::SURFACE_TYPE,
            egl::WINDOW_BIT,
            egl::RENDERABLE_TYPE,
            egl::OPENGL_ES3_BIT,
            egl::RED_SIZE,
            8,
            egl::GREEN_SIZE,
            8,
            egl::BLUE_SIZE,
            8,
            egl::ALPHA_SIZE,
            8,
            egl::NATIVE_VISUAL_ID,
            visual_id as egl::Int,
            egl::NONE,
        ];
        let config = match egl.choose_first_config(display, &config_attrs) {
            Ok(Some(config)) => config,
            Ok(None) => {
                release_display(&egl, display);
                return Err(format!(
                    "EGL: no RGBA8/alpha8 window config matching X11 ARGB visual 0x{visual_id:x}"
                ));
            }
            Err(error) => {
                release_display(&egl, display);
                return Err(format!("EGL choose config failed: {error}"));
            }
        };

        for (name, attribute) in [
            ("red", egl::RED_SIZE),
            ("green", egl::GREEN_SIZE),
            ("blue", egl::BLUE_SIZE),
            ("alpha", egl::ALPHA_SIZE),
        ] {
            match egl.get_config_attrib(display, config, attribute) {
                Ok(8) => {}
                Ok(other) => {
                    release_display(&egl, display);
                    return Err(format!(
                        "EGL config {name} size is {other}, expected 8 (RGBA8/alpha8 required)"
                    ));
                }
                Err(error) => {
                    release_display(&egl, display);
                    return Err(format!("EGL config query failed: {error}"));
                }
            }
        }

        let context_attrs = [
            egl::CONTEXT_MAJOR_VERSION,
            3,
            egl::CONTEXT_MINOR_VERSION,
            0,
            egl::NONE,
        ];
        let context = match egl.create_context(display, config, None, &context_attrs) {
            Ok(context) => context,
            Err(error) => {
                release_display(&egl, display);
                return Err(format!("EGL create OpenGL ES 3 context failed: {error}"));
            }
        };

        let surface = match unsafe {
            egl.create_window_surface(
                display,
                config,
                window_id as usize as egl::NativeWindowType,
                None,
            )
        } {
            Ok(surface) => surface,
            Err(error) => {
                let _ = egl.destroy_context(display, context);
                release_display(&egl, display);
                return Err(format!("EGL create window surface failed: {error}"));
            }
        };

        if let Err(error) = egl.make_current(display, Some(surface), Some(surface), Some(context)) {
            let _ = egl.destroy_surface(display, surface);
            let _ = egl.destroy_context(display, context);
            release_display(&egl, display);
            return Err(format!("EGL make current failed: {error}"));
        }

        let interval = if vsync { 1 } else { 0 };
        if let Err(error) = egl.swap_interval(display, interval) {
            let _ = egl.make_current(display, None, None, None);
            let _ = egl.destroy_surface(display, surface);
            let _ = egl.destroy_context(display, context);
            release_display(&egl, display);
            return Err(format!("EGL swap interval failed: {error}"));
        }

        let _ = (major, minor);
        Ok(Self {
            egl,
            display,
            surface,
            context,
            closed: false,
        })
    }

    pub fn proc_address(&self, name: &str) -> *const c_void {
        match self.egl.get_proc_address(name) {
            Some(function) => function as *const () as *const c_void,
            None => std::ptr::null(),
        }
    }

    pub fn make_current(&self) -> Result<(), String> {
        if self.closed {
            return Err("EGL context is closed".to_string());
        }
        self.egl
            .make_current(
                self.display,
                Some(self.surface),
                Some(self.surface),
                Some(self.context),
            )
            .map_err(|error| format!("eglMakeCurrent failed: {error}"))
    }

    pub fn swap_buffers(&self) -> Result<(), String> {
        self.egl
            .swap_buffers(self.display, self.surface)
            .map_err(|error| format!("eglSwapBuffers failed: {error}"))
    }

    pub fn close(&mut self) {
        if self.closed {
            return;
        }
        let _ = self.egl.make_current(self.display, None, None, None);
        let _ = self.egl.destroy_context(self.display, self.context);
        let _ = self.egl.destroy_surface(self.display, self.surface);
        release_display(&self.egl, self.display);
        self.closed = true;
    }
}

impl Drop for EglContext {
    fn drop(&mut self) {
        self.close();
    }
}
