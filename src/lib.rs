//! Touchpad Toolkit pure core (Phase 1): config, grammar, zones, engine, trace.
//! No X11, evdev, process, or clock dependencies live in this crate.

pub mod config;
pub mod engine;
pub mod gesture;
pub mod trace;
pub mod zones;
