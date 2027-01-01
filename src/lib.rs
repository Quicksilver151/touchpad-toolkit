//! Touchpad Toolkit core. Phases 1–2: pure config/grammar/engine/trace plus
//! evdev input, shell actions, replay, and the headless daemon.
//! No X11 dependencies live in this crate yet (HUD/tray arrive in Phases 3–4).

pub mod actions;
pub mod config;
pub mod config_ui;
pub mod engine;
pub mod gesture;
pub mod gl;
pub mod hud;
pub mod input;
pub mod media;
pub mod pointer;
pub mod replay;
pub mod session;
pub mod trace;
pub mod tray;
pub mod tray_font;
pub mod xim;
pub mod zones;
