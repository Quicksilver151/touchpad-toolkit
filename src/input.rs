//! Linux evdev touchpad discovery, selection, calibration, and protocol-B slot tracking.

use std::collections::BTreeMap;
use std::io;
use std::os::fd::{AsRawFd, RawFd};
use std::path::{Path, PathBuf};

use evdev::{
    AbsInfo, AbsoluteAxisCode, Device, EventType, InputEvent, KeyCode, PropType,
    SynchronizationCode,
};

use crate::config::{DeviceConfig, DeviceMode};
use crate::engine::Contact;

pub const MAX_SLOTS: usize = 64;

#[derive(Debug, Clone, PartialEq)]
pub struct PadGeometry {
    pub width_mm: f64,
    pub height_mm: f64,
    pub x_min: i32,
    pub x_max: i32,
    pub y_min: i32,
    pub y_max: i32,
    pub swap_xy: bool,
    pub invert_x: bool,
    pub invert_y: bool,
    pub resolution_used: bool,
}

impl PadGeometry {
    fn from_abs(x: AbsInfo, y: AbsInfo, cfg: &DeviceConfig) -> Result<Self, String> {
        let (x_min, x_max, y_min, y_max) = (x.minimum(), x.maximum(), y.minimum(), y.maximum());
        if x_max <= x_min || y_max <= y_min {
            return Err("touchpad reports degenerate MT axis ranges".into());
        }
        let span_x = (x_max - x_min) as f64;
        let span_y = (y_max - y_min) as f64;
        let mut w_from_res = None;
        let mut h_from_res = None;
        if x.resolution() > 0 {
            w_from_res = Some(span_x / x.resolution() as f64);
        }
        if y.resolution() > 0 {
            h_from_res = Some(span_y / y.resolution() as f64);
        }
        let mut width_mm = w_from_res.unwrap_or(cfg.width_mm);
        let mut height_mm = h_from_res.unwrap_or(cfg.height_mm);
        if cfg.swap_xy {
            std::mem::swap(&mut width_mm, &mut height_mm);
        }
        Ok(Self {
            width_mm,
            height_mm,
            x_min,
            x_max,
            y_min,
            y_max,
            swap_xy: cfg.swap_xy,
            invert_x: cfg.invert_x,
            invert_y: cfg.invert_y,
            resolution_used: w_from_res.is_some() && h_from_res.is_some(),
        })
    }

    /// Raw MT coordinates → normalized calibrated coordinates (x right, y down, top-left 0,0).
    pub fn normalize(&self, raw_x: i32, raw_y: i32) -> (f64, f64) {
        let mut x = (raw_x - self.x_min) as f64 / (self.x_max - self.x_min) as f64;
        let mut y = (raw_y - self.y_min) as f64 / (self.y_max - self.y_min) as f64;
        x = x.clamp(0.0, 1.0);
        y = y.clamp(0.0, 1.0);
        if self.swap_xy {
            std::mem::swap(&mut x, &mut y);
        }
        if self.invert_x {
            x = 1.0 - x;
        }
        if self.invert_y {
            y = 1.0 - y;
        }
        (x, y)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawContact {
    pub slot: u16,
    pub id: i32,
    pub raw_x: i32,
    pub raw_y: i32,
}

#[derive(Debug, Clone, Copy, Default)]
struct Slot {
    id: Option<i32>,
    x: Option<i32>,
    y: Option<i32>,
}

/// Pure protocol-B slot tracker fed one evdev event at a time.
#[derive(Debug, Clone)]
pub struct SlotTracker {
    slots: Vec<Slot>,
    current_slot: usize,
    frame_dirty: bool,
}

impl Default for SlotTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl SlotTracker {
    pub fn new() -> Self {
        Self {
            slots: vec![Slot::default(); MAX_SLOTS],
            current_slot: 0,
            frame_dirty: false,
        }
    }

    fn reset(&mut self) {
        self.slots.fill(Slot::default());
        self.current_slot = 0;
        self.frame_dirty = false;
    }

    /// Feed a raw evdev event. Returns a complete contact list only at a dirty SYN_REPORT.
    pub fn handle_event(&mut self, ev: &InputEvent) -> Option<Vec<RawContact>> {
        let ty = ev.event_type();
        let code = ev.code();
        let value = ev.value();
        if ty == EventType::SYNCHRONIZATION && code == SynchronizationCode::SYN_REPORT.0 {
            if !self.frame_dirty {
                return None;
            }
            self.frame_dirty = false;
            let mut out = Vec::new();
            for (idx, slot) in self.slots.iter().enumerate() {
                if let (Some(id), Some(x), Some(y)) = (slot.id, slot.x, slot.y) {
                    out.push(RawContact {
                        slot: idx as u16,
                        id,
                        raw_x: x,
                        raw_y: y,
                    });
                }
            }
            return Some(out);
        }
        if ty == EventType::SYNCHRONIZATION && code == SynchronizationCode::SYN_DROPPED.0 {
            self.reset();
            return None;
        }
        if ty != EventType::ABSOLUTE {
            return None;
        }
        if code == AbsoluteAxisCode::ABS_MT_SLOT.0 {
            if value >= 0 && (value as usize) < MAX_SLOTS {
                self.current_slot = value as usize;
            }
            return None;
        }
        let slot = &mut self.slots[self.current_slot];
        if code == AbsoluteAxisCode::ABS_MT_TRACKING_ID.0 {
            if value >= 0 {
                if slot.id.is_some() && slot.id != Some(value) {
                    slot.x = None;
                    slot.y = None;
                }
                slot.id = Some(value);
                self.frame_dirty = true;
            } else {
                slot.id = None;
                slot.x = None;
                slot.y = None;
                self.frame_dirty = true;
            }
        } else if code == AbsoluteAxisCode::ABS_MT_POSITION_X.0 {
            slot.x = Some(value);
            self.frame_dirty = true;
        } else if code == AbsoluteAxisCode::ABS_MT_POSITION_Y.0 {
            slot.y = Some(value);
            self.frame_dirty = true;
        }
        None
    }
}

#[derive(Debug, Clone)]
pub struct TouchpadInfo {
    pub path: PathBuf,
    pub name: String,
    pub supported: bool,
    pub reason: Option<String>,
    pub x_min: i32,
    pub x_max: i32,
    pub y_min: i32,
    pub y_max: i32,
    pub width_mm: f64,
    pub height_mm: f64,
    pub resolution_used: bool,
}

#[derive(Debug)]
struct Candidate {
    info: TouchpadInfo,
    device: Device,
}

fn abs_map(dev: &Device) -> Result<BTreeMap<u16, AbsInfo>, String> {
    let mut map = BTreeMap::new();
    for item in dev
        .get_absinfo()
        .map_err(|e| format!("cannot read abs info: {e}"))?
    {
        map.insert(item.0.0, item.1);
    }
    Ok(map)
}

fn classify(path: PathBuf, dev: Device) -> Result<Option<Candidate>, String> {
    let axes = abs_map(&dev)?;
    let has_mt_xy = axes.contains_key(&AbsoluteAxisCode::ABS_MT_POSITION_X.0)
        && axes.contains_key(&AbsoluteAxisCode::ABS_MT_POSITION_Y.0);
    if !has_mt_xy {
        return Ok(None);
    }
    if dev.properties().contains(PropType::DIRECT) {
        return Ok(None);
    }
    let pointer_or_finger = dev.properties().contains(PropType::POINTER)
        || dev.supported_keys().is_some_and(|k| {
            k.contains(KeyCode::BTN_TOOL_FINGER) || k.contains(KeyCode::BTN_TOUCH)
        });
    if !pointer_or_finger {
        return Ok(None);
    }
    let x = *axes.get(&AbsoluteAxisCode::ABS_MT_POSITION_X.0).unwrap();
    let y = *axes.get(&AbsoluteAxisCode::ABS_MT_POSITION_Y.0).unwrap();
    let mut missing = Vec::new();
    if !axes.contains_key(&AbsoluteAxisCode::ABS_MT_SLOT.0) {
        missing.push("ABS_MT_SLOT");
    }
    if !axes.contains_key(&AbsoluteAxisCode::ABS_MT_TRACKING_ID.0) {
        missing.push("ABS_MT_TRACKING_ID");
    }
    let supported = missing.is_empty();
    let reason = if supported {
        None
    } else {
        Some(format!("missing protocol-B axis {}", missing.join(", ")))
    };
    let fallback = DeviceConfig::default();
    let geom = PadGeometry::from_abs(x, y, &fallback).unwrap_or(PadGeometry {
        width_mm: fallback.width_mm,
        height_mm: fallback.height_mm,
        x_min: x.minimum(),
        x_max: x.maximum(),
        y_min: y.minimum(),
        y_max: y.maximum(),
        swap_xy: false,
        invert_x: false,
        invert_y: false,
        resolution_used: false,
    });
    let name = dev.name().unwrap_or("(unnamed touchpad)").to_string();
    Ok(Some(Candidate {
        info: TouchpadInfo {
            path,
            name,
            supported,
            reason,
            x_min: x.minimum(),
            x_max: x.maximum(),
            y_min: y.minimum(),
            y_max: y.maximum(),
            width_mm: geom.width_mm,
            height_mm: geom.height_mm,
            resolution_used: geom.resolution_used,
        },
        device: dev,
    }))
}

fn path_sort_key(path: &Path) -> (u32, String) {
    let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
    let idx = name
        .strip_prefix("event")
        .and_then(|n| n.parse::<u32>().ok())
        .unwrap_or(u32::MAX);
    (idx, path.to_string_lossy().into_owned())
}

/// All readable touchpad candidates in deterministic `/dev/input/eventN` order.
fn discover_candidates() -> Vec<Candidate> {
    let mut out = Vec::new();
    for (path, dev) in evdev::enumerate() {
        if let Ok(Some(c)) = classify(path, dev) {
            out.push(c);
        }
    }
    out.sort_by_key(|c| path_sort_key(&c.info.path));
    out
}

/// Enumerate readable touchpads (for `list`).
pub fn list_touchpads() -> Vec<TouchpadInfo> {
    discover_candidates().into_iter().map(|c| c.info).collect()
}

pub fn format_touchpad_line(info: &TouchpadInfo) -> String {
    let status = if info.supported {
        "supported".to_string()
    } else {
        format!(
            "unsupported ({})",
            info.reason.as_deref().unwrap_or("unknown")
        )
    };
    let source = if info.resolution_used {
        "resolution"
    } else {
        "fallback"
    };
    format!(
        "{}  {}  {:?}  x={}..{} y={}..{}  size={:.1}x{:.1}mm ({})  protocol={}",
        info.path.display(),
        status,
        info.name,
        info.x_min,
        info.x_max,
        info.y_min,
        info.y_max,
        info.width_mm,
        info.height_mm,
        source,
        if info.supported { "B" } else { "unsupported" }
    )
}

pub struct OpenTouchpad {
    pub path: PathBuf,
    pub name: String,
    device: Device,
    geometry: PadGeometry,
    tracker: SlotTracker,
}

impl OpenTouchpad {
    pub fn geometry(&self) -> &PadGeometry {
        &self.geometry
    }

    pub fn raw_fd(&self) -> RawFd {
        self.device.as_raw_fd()
    }

    fn from_candidate(c: Candidate, cfg: &DeviceConfig) -> Result<Self, String> {
        if !c.info.supported {
            return Err(format!(
                "touchpad {:?} at {} is unsupported: {}",
                c.info.name,
                c.info.path.display(),
                c.info.reason.as_deref().unwrap_or("unsupported protocol")
            ));
        }
        let axes = abs_map(&c.device)?;
        let x = *axes
            .get(&AbsoluteAxisCode::ABS_MT_POSITION_X.0)
            .ok_or("missing ABS_MT_POSITION_X")?;
        let y = *axes
            .get(&AbsoluteAxisCode::ABS_MT_POSITION_Y.0)
            .ok_or("missing ABS_MT_POSITION_Y")?;
        let geometry = PadGeometry::from_abs(x, y, cfg)?;
        let device = c.device;
        device
            .set_nonblocking(true)
            .map_err(|e| format!("cannot set nonblocking: {e}"))?;
        Ok(Self {
            path: c.info.path,
            name: c.info.name,
            device,
            geometry,
            tracker: SlotTracker::new(),
        })
    }

    /// Drain all currently available events, returning one calibrated contact frame per SYN_REPORT.
    pub fn drain_frames(&mut self) -> io::Result<Vec<Vec<Contact>>> {
        let mut frames = Vec::new();
        loop {
            let events = match self.device.fetch_events() {
                Ok(events) => events,
                Err(e)
                    if e.kind() == io::ErrorKind::WouldBlock
                        || e.raw_os_error() == Some(libc::EAGAIN) =>
                {
                    break;
                }
                Err(e) => return Err(e),
            };
            let mut any = false;
            for ev in events {
                any = true;
                if let Some(raws) = self.tracker.handle_event(&ev) {
                    let frame = raws
                        .into_iter()
                        .map(|rc| {
                            let (x, y) = self.geometry.normalize(rc.raw_x, rc.raw_y);
                            Contact::new(rc.slot, rc.id, x, y)
                        })
                        .collect();
                    frames.push(frame);
                }
            }
            if !any {
                break;
            }
        }
        Ok(frames)
    }
}

/// Resolve the configured device selection and open matching touchpad(s).
pub fn select_and_open(cfg: &DeviceConfig) -> Result<Vec<OpenTouchpad>, String> {
    if cfg.mode == DeviceMode::Path {
        let dev = Device::open(&cfg.path).map_err(|e| {
            format!(
                "cannot open touchpad {}: {e}. Check permissions (input group or udev ACL) and `touchpad-toolkit list`.",
                cfg.path
            )
        })?;
        let Some(c) = classify(PathBuf::from(&cfg.path), dev)? else {
            return Err(format!(
                "{} is not a touchpad (or is a direct touchscreen)",
                cfg.path
            ));
        };
        return Ok(vec![OpenTouchpad::from_candidate(c, cfg)?]);
    }
    let candidates: Vec<Candidate> = discover_candidates()
        .into_iter()
        .filter(|c| c.info.supported)
        .collect();
    let permission_hint = "no readable supported protocol-B touchpad found. Check permissions (input group or udev ACL) and run `touchpad-toolkit list`.";
    if candidates.is_empty() {
        return Err(permission_hint.into());
    }
    match cfg.mode {
        DeviceMode::Auto => Ok(vec![OpenTouchpad::from_candidate(
            candidates.into_iter().next().unwrap(),
            cfg,
        )?]),
        DeviceMode::All => candidates
            .into_iter()
            .map(|c| OpenTouchpad::from_candidate(c, cfg))
            .collect(),
        DeviceMode::Name => {
            let Some(c) = candidates.into_iter().find(|c| c.info.name == cfg.name) else {
                return Err(format!(
                    "no supported touchpad named {:?} found (see `touchpad-toolkit list`)",
                    cfg.name
                ));
            };
            Ok(vec![OpenTouchpad::from_candidate(c, cfg)?])
        }
        DeviceMode::Path => unreachable!(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn abs(value: i32, min: i32, max: i32, res: i32) -> AbsInfo {
        AbsInfo::new(value, min, max, 0, 0, res)
    }

    fn ev(ty: EventType, code: u16, value: i32) -> InputEvent {
        InputEvent::new(ty.0, code, value)
    }
    fn abs_ev(code: AbsoluteAxisCode, value: i32) -> InputEvent {
        ev(EventType::ABSOLUTE, code.0, value)
    }
    fn syn() -> InputEvent {
        ev(
            EventType::SYNCHRONIZATION,
            SynchronizationCode::SYN_REPORT.0,
            0,
        )
    }

    #[test]
    fn geometry_uses_resolution_and_fallback_then_calibrates() {
        let cfg = DeviceConfig::default();
        let g = PadGeometry::from_abs(abs(0, 0, 1000, 10), abs(0, 0, 700, 10), &cfg).unwrap();
        assert!((g.width_mm - 100.0).abs() < 1e-9 && (g.height_mm - 70.0).abs() < 1e-9);
        assert!(g.resolution_used);
        assert_eq!(g.normalize(500, 700), (0.5, 1.0));
        assert_eq!(g.normalize(-20, 9999), (0.0, 1.0));

        // Zero resolution falls back per axis.
        let fb = PadGeometry::from_abs(abs(0, 100, 300, 0), abs(0, 0, 1000, 20), &cfg).unwrap();
        assert_eq!((fb.width_mm, fb.height_mm), (100.0, 50.0));
        assert!(!fb.resolution_used);

        // Calibration order: normalize -> swap -> invert.
        let cal = DeviceConfig {
            swap_xy: true,
            invert_x: true,
            invert_y: false,
            width_mm: 80.0,
            height_mm: 50.0,
            ..Default::default()
        };
        let g = PadGeometry::from_abs(abs(0, 0, 80, 0), abs(0, 0, 50, 0), &cal).unwrap();
        assert_eq!((g.width_mm, g.height_mm), (50.0, 80.0));
        // raw (0,0) -> normalized (0,0) -> swap (0,0) -> invert_x => (1,0)
        assert_eq!(g.normalize(0, 0), (1.0, 0.0));
        // raw (80,50) -> (1,1) -> swap (1,1) -> invert_x => (0,1)
        assert_eq!(g.normalize(80, 50), (0.0, 1.0));
        let cal2 = DeviceConfig {
            swap_xy: true,
            invert_x: false,
            invert_y: true,
            ..cal
        };
        let g2 = PadGeometry::from_abs(abs(0, 0, 80, 0), abs(0, 0, 50, 0), &cal2).unwrap();
        // raw (0,0) -> swap (0,0) -> invert_y => (0,1)
        assert_eq!(g2.normalize(0, 0), (0.0, 1.0));
    }

    #[test]
    fn slot_tracker_frames_release_reuse_and_order() {
        let mut t = SlotTracker::new();
        // Frame 1: slot 0 and slot 1 down, with a duplicate update within the frame.
        assert!(
            t.handle_event(&abs_ev(AbsoluteAxisCode::ABS_MT_SLOT, 0))
                .is_none()
        );
        assert!(
            t.handle_event(&abs_ev(AbsoluteAxisCode::ABS_MT_TRACKING_ID, 10))
                .is_none()
        );
        assert!(
            t.handle_event(&abs_ev(AbsoluteAxisCode::ABS_MT_POSITION_X, 100))
                .is_none()
        );
        assert!(
            t.handle_event(&abs_ev(AbsoluteAxisCode::ABS_MT_POSITION_Y, 200))
                .is_none()
        );
        assert!(
            t.handle_event(&abs_ev(AbsoluteAxisCode::ABS_MT_SLOT, 1))
                .is_none()
        );
        assert!(
            t.handle_event(&abs_ev(AbsoluteAxisCode::ABS_MT_TRACKING_ID, 11))
                .is_none()
        );
        assert!(
            t.handle_event(&abs_ev(AbsoluteAxisCode::ABS_MT_POSITION_Y, 250))
                .is_none()
        );
        assert!(
            t.handle_event(&abs_ev(AbsoluteAxisCode::ABS_MT_POSITION_X, 150))
                .is_none()
        );
        let f = t.handle_event(&syn()).unwrap();
        assert_eq!(
            f,
            vec![
                RawContact {
                    slot: 0,
                    id: 10,
                    raw_x: 100,
                    raw_y: 200
                },
                RawContact {
                    slot: 1,
                    id: 11,
                    raw_x: 150,
                    raw_y: 250
                },
            ]
        );
        // A SYN_REPORT without MT changes emits nothing.
        assert!(t.handle_event(&syn()).is_none());

        // Positions before tracking id in the same frame still work.
        assert!(
            t.handle_event(&abs_ev(AbsoluteAxisCode::ABS_MT_SLOT, 0))
                .is_none()
        );
        assert!(
            t.handle_event(&abs_ev(AbsoluteAxisCode::ABS_MT_TRACKING_ID, -1))
                .is_none()
        );
        assert!(
            t.handle_event(&abs_ev(AbsoluteAxisCode::ABS_MT_POSITION_X, 400))
                .is_none()
        );
        assert!(
            t.handle_event(&abs_ev(AbsoluteAxisCode::ABS_MT_POSITION_Y, 500))
                .is_none()
        );
        assert!(
            t.handle_event(&abs_ev(AbsoluteAxisCode::ABS_MT_TRACKING_ID, 12))
                .is_none()
        );
        let f = t.handle_event(&syn()).unwrap();
        assert_eq!(
            f,
            vec![
                RawContact {
                    slot: 0,
                    id: 12,
                    raw_x: 400,
                    raw_y: 500
                },
                RawContact {
                    slot: 1,
                    id: 11,
                    raw_x: 150,
                    raw_y: 250
                },
            ]
        );

        // Release slot 0 then slot 1; each dirty SYN_REPORT yields a frame, the last empty.
        assert!(
            t.handle_event(&abs_ev(AbsoluteAxisCode::ABS_MT_SLOT, 0))
                .is_none()
        );
        assert!(
            t.handle_event(&abs_ev(AbsoluteAxisCode::ABS_MT_TRACKING_ID, -1))
                .is_none()
        );
        let f = t.handle_event(&syn()).unwrap();
        assert_eq!(
            f,
            vec![RawContact {
                slot: 1,
                id: 11,
                raw_x: 150,
                raw_y: 250
            }]
        );
        assert!(
            t.handle_event(&abs_ev(AbsoluteAxisCode::ABS_MT_SLOT, 1))
                .is_none()
        );
        assert!(
            t.handle_event(&abs_ev(AbsoluteAxisCode::ABS_MT_TRACKING_ID, -1))
                .is_none()
        );
        assert_eq!(t.handle_event(&syn()).unwrap(), vec![]);

        // Slot reuse gets a new id and never leaks old coordinates if positions are missing.
        assert!(
            t.handle_event(&abs_ev(AbsoluteAxisCode::ABS_MT_TRACKING_ID, 20))
                .is_none()
        );
        assert_eq!(t.handle_event(&syn()).unwrap(), vec![]);
        // Out-of-range slots are ignored, unknown events ignored.
        assert!(
            t.handle_event(&abs_ev(AbsoluteAxisCode::ABS_MT_SLOT, 99))
                .is_none()
        );
        assert!(
            t.handle_event(&ev(EventType::KEY, KeyCode::BTN_TOUCH.0, 1))
                .is_none()
        );
        assert!(t.handle_event(&syn()).is_none());
        // SYN_DROPPED resets state.
        let mut t2 = SlotTracker::new();
        t2.handle_event(&abs_ev(AbsoluteAxisCode::ABS_MT_TRACKING_ID, 5));
        t2.handle_event(&ev(
            EventType::SYNCHRONIZATION,
            SynchronizationCode::SYN_DROPPED.0,
            0,
        ));
        assert!(t2.handle_event(&syn()).is_none());
    }

    #[test]
    fn format_line_marks_support_and_dimensions() {
        let info = TouchpadInfo {
            path: PathBuf::from("/dev/input/event13"),
            name: "ASUP1411:00 093A:200B Touchpad".into(),
            supported: true,
            reason: None,
            x_min: 0,
            x_max: 1000,
            y_min: 0,
            y_max: 700,
            width_mm: 100.0,
            height_mm: 70.0,
            resolution_used: false,
        };
        let line = format_touchpad_line(&info);
        assert!(line.contains("supported"));
        assert!(line.contains("ASUP1411"));
        assert!(line.contains("size=100.0x70.0mm (fallback)"));
        assert!(line.contains("protocol=B"));
        let bad = TouchpadInfo {
            supported: false,
            reason: Some("missing ABS_MT_SLOT".into()),
            ..info
        };
        let line = format_touchpad_line(&bad);
        assert!(line.contains("unsupported (missing ABS_MT_SLOT)"));
        assert!(line.contains("protocol=unsupported"));
    }
}
