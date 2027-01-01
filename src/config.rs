//! Strict TOML configuration schema, validation, XDG paths, and default template.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::gesture::{GateConstraint, Gesture, parse_gesture};
use crate::zones::Zone;

pub const DEFAULT_CONFIG_TEMPLATE: &str = include_str!("../config.toml");
const APP_NAME: &str = "touchpad-toolkit";
const CONFIG_NAME: &str = "config";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError(pub String);

impl ConfigError {
    fn new(msg: impl Into<String>) -> Self {
        Self(msg.into())
    }
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ConfigError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DeviceMode {
    #[default]
    Auto,
    All,
    Name,
    Path,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DeviceConfig {
    pub mode: DeviceMode,
    pub name: String,
    pub path: String,
    pub swap_xy: bool,
    pub invert_x: bool,
    pub invert_y: bool,
    pub width_mm: f64,
    pub height_mm: f64,
}

impl Default for DeviceConfig {
    fn default() -> Self {
        Self {
            mode: DeviceMode::Auto,
            name: String::new(),
            path: String::new(),
            swap_xy: false,
            invert_x: false,
            invert_y: false,
            width_mm: 100.0,
            height_mm: 70.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct EngineConfig {
    pub swipe_threshold_mm: f64,
    pub pinch_threshold_mm: f64,
    pub rotate_threshold_deg: f64,
    pub tap_max_ms: u64,
    pub tap_slop_mm: f64,
    pub hold_ms: u64,
    pub hold_slop_mm: f64,
    pub gate_slop_mm: f64,
    pub timeout_ms: u64,
    pub lock_pointer: bool,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            swipe_threshold_mm: 25.0,
            pinch_threshold_mm: 15.0,
            rotate_threshold_deg: 15.0,
            tap_max_ms: 250,
            tap_slop_mm: 8.0,
            hold_ms: 500,
            hold_slop_mm: 8.0,
            gate_slop_mm: 10.0,
            timeout_ms: 1500,
            lock_pointer: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct HudConfig {
    pub item_width: f64,
    pub item_height: f64,
    pub item_gap: f64,
    pub padding: f64,
    pub margin_top: f64,
    pub pad_map_x: f64,
    pub pad_map_y: f64,
    pub corner_radius: f64,
    pub font_size: f64,
    pub background: String,
    pub surface: String,
    pub border: String,
    pub text: String,
    pub accent: String,
    pub accent_text: String,
}

impl Default for HudConfig {
    fn default() -> Self {
        Self {
            item_width: 132.0,
            item_height: 44.0,
            item_gap: 8.0,
            padding: 10.0,
            margin_top: 16.0,
            pad_map_x: 1.0,
            pad_map_y: 0.0,
            corner_radius: 12.0,
            font_size: 15.0,
            background: "#1e1e2e".into(),
            surface: "#313244".into(),
            border: "#45475a".into(),
            text: "#cdd6f4".into(),
            accent: "#b4befe".into(),
            accent_text: "#1e1e2e".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trigger {
    pub gesture: Gesture,
    pub zone: Option<String>,
    pub end_zone: Option<String>,
    pub gate: Option<GateConstraint>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    pub name: String,
    pub trigger: Trigger,
    pub command: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sequence {
    pub name: String,
    pub window_ms: u64,
    pub steps: Vec<Trigger>,
    pub command: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AxisKind {
    X,
    Y,
}

impl AxisKind {
    pub fn as_str(self) -> &'static str {
        match self {
            AxisKind::X => "x",
            AxisKind::Y => "y",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AxisMode {
    Absolute,
    Relative,
}

impl AxisMode {
    pub fn as_str(self) -> &'static str {
        match self {
            AxisMode::Absolute => "absolute",
            AxisMode::Relative => "relative",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AxisAction {
    #[default]
    Command,
    MediaSeek,
}

impl AxisAction {
    pub fn as_str(self) -> &'static str {
        match self {
            AxisAction::Command => "command",
            AxisAction::MediaSeek => "media_seek",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AxisOnLeave {
    #[default]
    Continue,
    Cancel,
    Undo,
}

impl AxisOnLeave {
    pub fn as_str(self) -> &'static str {
        match self {
            AxisOnLeave::Continue => "continue",
            AxisOnLeave::Cancel => "cancel",
            AxisOnLeave::Undo => "undo",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaConfig {
    pub player: String,
}

impl Default for MediaConfig {
    fn default() -> Self {
        Self {
            player: "auto".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Axis {
    pub name: String,
    pub zone: String,
    pub axis: AxisKind,
    pub fingers: u8,
    pub hold_ms: u64,
    pub mode: AxisMode,
    pub step_pct: f64,
    pub invert: bool,
    pub label: String,
    pub overlay: bool,
    pub action: AxisAction,
    pub on_leave: AxisOnLeave,
    /// Present only for `action = media_seek` with `mode = relative`; defaults to 5000.
    pub seek_step_ms: Option<u64>,
    pub command: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockItem {
    pub label: String,
    pub command: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dock {
    pub name: String,
    pub zone: String,
    pub fingers: u8,
    pub hold_ms: u64,
    pub items: Vec<DockItem>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub device: DeviceConfig,
    pub engine: EngineConfig,
    pub media: MediaConfig,
    pub zones: BTreeMap<String, Zone>,
    pub hud: HudConfig,
    pub bindings: Vec<Binding>,
    pub sequences: Vec<Sequence>,
    pub axes: Vec<Axis>,
    pub docks: Vec<Dock>,
}

#[derive(Debug, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct RawConfig {
    device: RawDevice,
    engine: RawEngine,
    media: RawMedia,
    zones: BTreeMap<String, RawZone>,
    hud: RawHud,
    bindings: Vec<RawBinding>,
    sequences: Vec<RawSequence>,
    axes: Vec<RawAxis>,
    docks: Vec<RawDock>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct RawDevice {
    mode: String,
    name: String,
    path: String,
    swap_xy: bool,
    invert_x: bool,
    invert_y: bool,
    width_mm: f64,
    height_mm: f64,
}

impl Default for RawDevice {
    fn default() -> Self {
        Self {
            mode: "auto".into(),
            name: String::new(),
            path: String::new(),
            swap_xy: false,
            invert_x: false,
            invert_y: false,
            width_mm: 100.0,
            height_mm: 70.0,
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct RawEngine {
    swipe_threshold_mm: f64,
    pinch_threshold_mm: f64,
    rotate_threshold_deg: f64,
    tap_max_ms: u64,
    tap_slop_mm: f64,
    hold_ms: u64,
    hold_slop_mm: f64,
    gate_slop_mm: f64,
    timeout_ms: u64,
    lock_pointer: bool,
}

impl Default for RawEngine {
    fn default() -> Self {
        Self {
            swipe_threshold_mm: 25.0,
            pinch_threshold_mm: 15.0,
            rotate_threshold_deg: 15.0,
            tap_max_ms: 250,
            tap_slop_mm: 8.0,
            hold_ms: 500,
            hold_slop_mm: 8.0,
            gate_slop_mm: 10.0,
            timeout_ms: 1500,
            lock_pointer: true,
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawZone {
    rect: [f64; 4],
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct RawMedia {
    player: String,
}

impl Default for RawMedia {
    fn default() -> Self {
        Self {
            player: "auto".into(),
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct RawHud {
    item_width: f64,
    item_height: f64,
    item_gap: f64,
    padding: f64,
    margin_top: f64,
    pad_map_x: f64,
    pad_map_y: f64,
    corner_radius: f64,
    font_size: f64,
    background: String,
    surface: String,
    border: String,
    text: String,
    accent: String,
    accent_text: String,
}

impl Default for RawHud {
    fn default() -> Self {
        Self {
            item_width: 132.0,
            item_height: 44.0,
            item_gap: 8.0,
            padding: 10.0,
            margin_top: 16.0,
            pad_map_x: 1.0,
            pad_map_y: 0.0,
            corner_radius: 12.0,
            font_size: 15.0,
            background: "#1e1e2e".into(),
            surface: "#313244".into(),
            border: "#45475a".into(),
            text: "#cdd6f4".into(),
            accent: "#b4befe".into(),
            accent_text: "#1e1e2e".into(),
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawBinding {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    gesture: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    zone: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    end_zone: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    gate_zone: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    gate_fingers: Option<u8>,
    command: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawStep {
    gesture: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    zone: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    end_zone: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    gate_zone: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    gate_fingers: Option<u8>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSequence {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    window_ms: u64,
    steps: Vec<RawStep>,
    command: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAxis {
    name: String,
    zone: String,
    axis: String,
    fingers: u8,
    mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    command: Option<String>,
    #[serde(default)]
    hold_ms: u64,
    #[serde(default = "default_step_pct")]
    step_pct: f64,
    #[serde(default)]
    invert: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    label: Option<String>,
    #[serde(default)]
    overlay: bool,
    #[serde(
        default = "default_axis_action",
        skip_serializing_if = "is_default_axis_action"
    )]
    action: String,
    #[serde(
        default = "default_axis_on_leave",
        skip_serializing_if = "is_default_axis_on_leave"
    )]
    on_leave: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    seek_step_ms: Option<u64>,
}

fn default_step_pct() -> f64 {
    2.0
}

fn default_axis_action() -> String {
    "command".into()
}

fn default_axis_on_leave() -> String {
    "continue".into()
}

fn is_default_axis_action(value: &str) -> bool {
    value == "command"
}

fn is_default_axis_on_leave(value: &str) -> bool {
    value == "continue"
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDock {
    name: String,
    zone: String,
    fingers: u8,
    #[serde(default)]
    hold_ms: u64,
    items: Vec<RawDockItem>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDockItem {
    label: String,
    command: String,
}

fn finite_range(path: &str, value: f64, lo: f64, hi: f64) -> Result<f64, ConfigError> {
    if !value.is_finite() || value < lo || value > hi {
        return Err(ConfigError::new(format!(
            "{path}: expected a finite number in {lo}..={hi}, got {value}"
        )));
    }
    Ok(value)
}

fn validate_text(path: &str, value: &str, max: usize) -> Result<(), ConfigError> {
    let t = value.trim();
    if t.is_empty() {
        return Err(ConfigError::new(format!("{path}: must not be empty")));
    }
    if value.chars().count() > max {
        return Err(ConfigError::new(format!(
            "{path}: must be at most {max} characters"
        )));
    }
    Ok(())
}

fn validate_color(path: &str, value: &str) -> Result<String, ConfigError> {
    let v = value.trim();
    let hex = v.strip_prefix('#').unwrap_or("");
    if v.len() != 7 || hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(ConfigError::new(format!(
            "{path}: expected #rrggbb colour, got {value:?}"
        )));
    }
    Ok(format!("#{}", hex.to_ascii_lowercase()))
}

fn validate_zone_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn validate_media_player(value: &str) -> Result<String, ConfigError> {
    let v = value.trim();
    if v == "auto" {
        return Ok(v.to_string());
    }
    const PREFIX: &str = "org.mpris.MediaPlayer2.";
    if !v.starts_with(PREFIX)
        || v.len() <= PREFIX.len()
        || v.len() > 255
        || !v
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'.')
    {
        return Err(ConfigError::new(format!(
            "media.player: expected \"auto\" or an exact org.mpris.MediaPlayer2.* bus name, got {value:?}"
        )));
    }
    Ok(v.to_string())
}

fn parse_trigger(
    path: &str,
    gesture: &str,
    zone: Option<&str>,
    end_zone: Option<&str>,
    gate_zone: Option<&str>,
    gate_fingers: Option<u8>,
    zones: &BTreeMap<String, Zone>,
) -> Result<Trigger, ConfigError> {
    let gesture =
        parse_gesture(gesture).map_err(|e| ConfigError::new(format!("{path}.gesture: {e}")))?;
    let check_zone = |field: &str, value: &str| -> Result<(), ConfigError> {
        if zones.contains_key(value) {
            Ok(())
        } else {
            Err(ConfigError::new(format!(
                "{path}.{field}: unknown zone {value:?}"
            )))
        }
    };
    if let Some(z) = zone {
        check_zone("zone", z)?;
    }
    if let Some(z) = end_zone {
        check_zone("end_zone", z)?;
    }
    let gate = match (gate_zone, gate_fingers) {
        (None, Some(_)) => {
            return Err(ConfigError::new(format!(
                "{path}.gate_fingers: gate_fingers requires gate_zone"
            )));
        }
        (Some(z), fingers) => {
            check_zone("gate_zone", z)?;
            let k = fingers.unwrap_or(1);
            if !(1..=3).contains(&k) {
                return Err(ConfigError::new(format!(
                    "{path}.gate_fingers: expected 1..=3, got {k}"
                )));
            }
            if let Some(n) = gesture.fingers
                && n + k > 5
            {
                return Err(ConfigError::new(format!(
                    "{path}: exact finger count {n} + gate_fingers {k} exceeds 5 contacts"
                )));
            }
            Some(GateConstraint {
                zone: z.to_string(),
                fingers: k,
            })
        }
        (None, None) => None,
    };
    Ok(Trigger {
        gesture,
        zone: zone.map(str::to_string),
        end_zone: end_zone.map(str::to_string),
        gate,
    })
}

fn trigger_to_raw_step(t: &Trigger) -> RawStep {
    RawStep {
        gesture: t.gesture.to_string(),
        zone: t.zone.clone(),
        end_zone: t.end_zone.clone(),
        gate_zone: t.gate.as_ref().map(|g| g.zone.clone()),
        gate_fingers: t.gate.as_ref().map(|g| g.fingers),
    }
}

impl Config {
    pub fn parse(text: &str) -> Result<Self, ConfigError> {
        let raw: RawConfig = toml::from_str(text).map_err(|e| ConfigError::new(e.to_string()))?;
        Config::from_raw(raw)
    }

    pub fn template() -> &'static str {
        DEFAULT_CONFIG_TEMPLATE
    }

    /// Serialize the typed config to the canonical TOML schema (used by the GUI/raw view).
    pub fn to_toml_string(&self) -> Result<String, ConfigError> {
        let mode = match self.device.mode {
            DeviceMode::Auto => "auto",
            DeviceMode::All => "all",
            DeviceMode::Name => "name",
            DeviceMode::Path => "path",
        };
        let raw = RawConfig {
            device: RawDevice {
                mode: mode.into(),
                name: self.device.name.clone(),
                path: self.device.path.clone(),
                swap_xy: self.device.swap_xy,
                invert_x: self.device.invert_x,
                invert_y: self.device.invert_y,
                width_mm: self.device.width_mm,
                height_mm: self.device.height_mm,
            },
            engine: RawEngine {
                swipe_threshold_mm: self.engine.swipe_threshold_mm,
                pinch_threshold_mm: self.engine.pinch_threshold_mm,
                rotate_threshold_deg: self.engine.rotate_threshold_deg,
                tap_max_ms: self.engine.tap_max_ms,
                tap_slop_mm: self.engine.tap_slop_mm,
                hold_ms: self.engine.hold_ms,
                hold_slop_mm: self.engine.hold_slop_mm,
                gate_slop_mm: self.engine.gate_slop_mm,
                timeout_ms: self.engine.timeout_ms,
                lock_pointer: self.engine.lock_pointer,
            },
            media: RawMedia {
                player: self.media.player.clone(),
            },
            zones: self
                .zones
                .values()
                .map(|z| {
                    (
                        z.name.clone(),
                        RawZone {
                            rect: [z.x * 100.0, z.y * 100.0, z.w * 100.0, z.h * 100.0],
                        },
                    )
                })
                .collect(),
            hud: RawHud {
                item_width: self.hud.item_width,
                item_height: self.hud.item_height,
                item_gap: self.hud.item_gap,
                padding: self.hud.padding,
                margin_top: self.hud.margin_top,
                pad_map_x: self.hud.pad_map_x,
                pad_map_y: self.hud.pad_map_y,
                corner_radius: self.hud.corner_radius,
                font_size: self.hud.font_size,
                background: self.hud.background.clone(),
                surface: self.hud.surface.clone(),
                border: self.hud.border.clone(),
                text: self.hud.text.clone(),
                accent: self.hud.accent.clone(),
                accent_text: self.hud.accent_text.clone(),
            },
            bindings: self
                .bindings
                .iter()
                .map(|b| RawBinding {
                    name: Some(b.name.clone()),
                    gesture: b.trigger.gesture.to_string(),
                    zone: b.trigger.zone.clone(),
                    end_zone: b.trigger.end_zone.clone(),
                    gate_zone: b.trigger.gate.as_ref().map(|g| g.zone.clone()),
                    gate_fingers: b.trigger.gate.as_ref().map(|g| g.fingers),
                    command: b.command.clone(),
                })
                .collect(),
            sequences: self
                .sequences
                .iter()
                .map(|sq| RawSequence {
                    name: Some(sq.name.clone()),
                    window_ms: sq.window_ms,
                    steps: sq.steps.iter().map(trigger_to_raw_step).collect(),
                    command: sq.command.clone(),
                })
                .collect(),
            axes: self
                .axes
                .iter()
                .map(|a| RawAxis {
                    name: a.name.clone(),
                    zone: a.zone.clone(),
                    axis: a.axis.as_str().into(),
                    fingers: a.fingers,
                    mode: a.mode.as_str().into(),
                    command: (a.action == AxisAction::Command).then(|| a.command.clone()),
                    hold_ms: a.hold_ms,
                    step_pct: a.step_pct,
                    invert: a.invert,
                    label: Some(a.label.clone()),
                    overlay: a.overlay,
                    action: a.action.as_str().into(),
                    on_leave: a.on_leave.as_str().into(),
                    seek_step_ms: a.seek_step_ms,
                })
                .collect(),
            docks: self
                .docks
                .iter()
                .map(|d| RawDock {
                    name: d.name.clone(),
                    zone: d.zone.clone(),
                    fingers: d.fingers,
                    hold_ms: d.hold_ms,
                    items: d
                        .items
                        .iter()
                        .map(|it| RawDockItem {
                            label: it.label.clone(),
                            command: it.command.clone(),
                        })
                        .collect(),
                })
                .collect(),
        };
        toml::to_string_pretty(&raw)
            .map_err(|e| ConfigError::new(format!("cannot serialize config: {e}")))
    }

    /// Re-validate the current typed config through the canonical parser.
    pub fn validate_roundtrip(&self) -> Result<Config, ConfigError> {
        Config::parse(&self.to_toml_string()?)
    }

    fn from_raw(raw: RawConfig) -> Result<Self, ConfigError> {
        // Device.
        let mode = match raw.device.mode.as_str() {
            "auto" => DeviceMode::Auto,
            "all" => DeviceMode::All,
            "name" => DeviceMode::Name,
            "path" => DeviceMode::Path,
            other => {
                return Err(ConfigError::new(format!(
                    "device.mode: expected auto, all, name, or path, got {other:?}"
                )));
            }
        };
        if mode == DeviceMode::Name && raw.device.name.trim().is_empty() {
            return Err(ConfigError::new(
                "device.name: required when mode = \"name\"",
            ));
        }
        if mode == DeviceMode::Path {
            if raw.device.path.trim().is_empty() {
                return Err(ConfigError::new(
                    "device.path: required when mode = \"path\"",
                ));
            }
            if !Path::new(&raw.device.path).is_absolute() {
                return Err(ConfigError::new("device.path: must be an absolute path"));
            }
        }
        let device = DeviceConfig {
            mode,
            name: raw.device.name,
            path: raw.device.path,
            swap_xy: raw.device.swap_xy,
            invert_x: raw.device.invert_x,
            invert_y: raw.device.invert_y,
            width_mm: finite_range("device.width_mm", raw.device.width_mm, 10.0, 500.0)?,
            height_mm: finite_range("device.height_mm", raw.device.height_mm, 10.0, 500.0)?,
        };

        // Engine.
        let r = &raw.engine;
        let engine = EngineConfig {
            swipe_threshold_mm: finite_range(
                "engine.swipe_threshold_mm",
                r.swipe_threshold_mm,
                1.0,
                200.0,
            )?,
            pinch_threshold_mm: finite_range(
                "engine.pinch_threshold_mm",
                r.pinch_threshold_mm,
                1.0,
                100.0,
            )?,
            rotate_threshold_deg: finite_range(
                "engine.rotate_threshold_deg",
                r.rotate_threshold_deg,
                1.0,
                180.0,
            )?,
            tap_max_ms: if (20..=2000).contains(&r.tap_max_ms) {
                r.tap_max_ms
            } else {
                return Err(ConfigError::new(format!(
                    "engine.tap_max_ms: expected 20..=2000, got {}",
                    r.tap_max_ms
                )));
            },
            tap_slop_mm: finite_range("engine.tap_slop_mm", r.tap_slop_mm, 0.5, 50.0)?,
            hold_ms: if (50..=5000).contains(&r.hold_ms) {
                r.hold_ms
            } else {
                return Err(ConfigError::new(format!(
                    "engine.hold_ms: expected 50..=5000, got {}",
                    r.hold_ms
                )));
            },
            hold_slop_mm: finite_range("engine.hold_slop_mm", r.hold_slop_mm, 0.5, 50.0)?,
            gate_slop_mm: finite_range("engine.gate_slop_mm", r.gate_slop_mm, 0.5, 50.0)?,
            timeout_ms: if r.timeout_ms <= 60000 {
                r.timeout_ms
            } else {
                return Err(ConfigError::new(format!(
                    "engine.timeout_ms: expected 0..=60000, got {}",
                    r.timeout_ms
                )));
            },
            lock_pointer: r.lock_pointer,
        };

        // Media.
        let media = MediaConfig {
            player: validate_media_player(&raw.media.player)?,
        };

        // Zones.
        if raw.zones.len() > 64 {
            return Err(ConfigError::new(format!(
                "zones: at most 64 zones are allowed, got {}",
                raw.zones.len()
            )));
        }
        let mut zones = BTreeMap::new();
        for (name, rz) in raw.zones {
            if !validate_zone_name(&name) {
                return Err(ConfigError::new(format!(
                    "zones.{name}: zone names must match [A-Za-z0-9_-]+ and be at most 64 characters"
                )));
            }
            let [x, y, w, h] = rz.rect;
            for (idx, v) in [x, y, w, h].iter().enumerate() {
                if !v.is_finite() || *v < 0.0 || *v > 100.0 {
                    return Err(ConfigError::new(format!(
                        "zones.{name}.rect[{idx}]: expected a finite percentage in 0..=100, got {v}"
                    )));
                }
            }
            if w <= 0.0 || h <= 0.0 || x + w > 100.0 + 1e-9 || y + h > 100.0 + 1e-9 {
                return Err(ConfigError::new(format!(
                    "zones.{name}.rect: expected w > 0, h > 0, x + w <= 100, y + h <= 100; got [{x}, {y}, {w}, {h}]"
                )));
            }
            zones.insert(name.clone(), Zone::from_percent(name, rz.rect));
        }

        // HUD.
        let h = &raw.hud;
        let hud = HudConfig {
            item_width: finite_range("hud.item_width", h.item_width, 48.0, 400.0)?,
            item_height: finite_range("hud.item_height", h.item_height, 24.0, 120.0)?,
            item_gap: finite_range("hud.item_gap", h.item_gap, 0.0, 64.0)?,
            padding: finite_range("hud.padding", h.padding, 0.0, 64.0)?,
            margin_top: finite_range("hud.margin_top", h.margin_top, 0.0, 400.0)?,
            pad_map_x: finite_range("hud.pad_map_x", h.pad_map_x, 0.0, 1.0)?,
            pad_map_y: finite_range("hud.pad_map_y", h.pad_map_y, 0.0, 1.0)?,
            corner_radius: finite_range("hud.corner_radius", h.corner_radius, 0.0, 64.0)?,
            font_size: finite_range("hud.font_size", h.font_size, 9.0, 48.0)?,
            background: validate_color("hud.background", &h.background)?,
            surface: validate_color("hud.surface", &h.surface)?,
            border: validate_color("hud.border", &h.border)?,
            text: validate_color("hud.text", &h.text)?,
            accent: validate_color("hud.accent", &h.accent)?,
            accent_text: validate_color("hud.accent_text", &h.accent_text)?,
        };

        // Bindings.
        if raw.bindings.len() > 256 {
            return Err(ConfigError::new(format!(
                "bindings: at most 256 bindings are allowed, got {}",
                raw.bindings.len()
            )));
        }
        let mut bindings = Vec::new();
        let mut binding_names = BTreeSet::new();
        let mut sequence_names = BTreeSet::new();
        let mut axis_names = BTreeSet::new();
        let mut dock_names = BTreeSet::new();
        for (i, rb) in raw.bindings.into_iter().enumerate() {
            let path = format!("bindings[{i}]");
            let name = rb.name.unwrap_or_else(|| format!("binding-{}", i + 1));
            validate_text(&format!("{path}.name"), &name, 80)?;
            if !binding_names.insert(name.clone()) {
                return Err(ConfigError::new(format!(
                    "{path}.name: duplicate binding name {name:?}"
                )));
            }
            let trigger = parse_trigger(
                &path,
                &rb.gesture,
                rb.zone.as_deref(),
                rb.end_zone.as_deref(),
                rb.gate_zone.as_deref(),
                rb.gate_fingers,
                &zones,
            )?;
            validate_text(&format!("{path}.command"), &rb.command, usize::MAX)?;
            bindings.push(Binding {
                name,
                trigger,
                command: rb.command,
            });
        }

        // Sequences.
        if raw.sequences.len() > 32 {
            return Err(ConfigError::new(format!(
                "sequences: at most 32 sequences are allowed, got {}",
                raw.sequences.len()
            )));
        }
        let mut sequences = Vec::new();
        for (i, rs) in raw.sequences.into_iter().enumerate() {
            let path = format!("sequences[{i}]");
            let name = rs.name.unwrap_or_else(|| format!("sequence-{}", i + 1));
            validate_text(&format!("{path}.name"), &name, 80)?;
            if !sequence_names.insert(name.clone()) {
                return Err(ConfigError::new(format!(
                    "{path}.name: duplicate sequence name {name:?}"
                )));
            }
            if !(50..=10000).contains(&rs.window_ms) {
                return Err(ConfigError::new(format!(
                    "{path}.window_ms: expected 50..=10000, got {}",
                    rs.window_ms
                )));
            }
            if !(2..=6).contains(&rs.steps.len()) {
                return Err(ConfigError::new(format!(
                    "{path}.steps: expected 2..=6 steps, got {}",
                    rs.steps.len()
                )));
            }
            validate_text(&format!("{path}.command"), &rs.command, usize::MAX)?;
            let mut steps = Vec::new();
            for (j, st) in rs.steps.into_iter().enumerate() {
                let spath = format!("{path}.steps[{j}]");
                steps.push(parse_trigger(
                    &spath,
                    &st.gesture,
                    st.zone.as_deref(),
                    st.end_zone.as_deref(),
                    st.gate_zone.as_deref(),
                    st.gate_fingers,
                    &zones,
                )?);
            }
            sequences.push(Sequence {
                name,
                window_ms: rs.window_ms,
                steps,
                command: rs.command,
            });
        }

        // Axes.
        if raw.axes.len() > 16 {
            return Err(ConfigError::new(format!(
                "axes: at most 16 axes are allowed, got {}",
                raw.axes.len()
            )));
        }
        let mut axes = Vec::new();
        for (i, ra) in raw.axes.into_iter().enumerate() {
            let path = format!("axes[{i}]");
            validate_text(&format!("{path}.name"), &ra.name, 80)?;
            if !axis_names.insert(ra.name.clone()) {
                return Err(ConfigError::new(format!(
                    "{path}.name: duplicate axis name {:?}",
                    ra.name
                )));
            }
            if !zones.contains_key(&ra.zone) {
                return Err(ConfigError::new(format!(
                    "{path}.zone: unknown zone {:?}",
                    ra.zone
                )));
            }
            let axis = match ra.axis.as_str() {
                "x" => AxisKind::X,
                "y" => AxisKind::Y,
                other => {
                    return Err(ConfigError::new(format!(
                        "{path}.axis: expected \"x\" or \"y\", got {other:?}"
                    )));
                }
            };
            if !(1..=5).contains(&ra.fingers) {
                return Err(ConfigError::new(format!(
                    "{path}.fingers: expected 1..=5, got {}",
                    ra.fingers
                )));
            }
            if ra.hold_ms > 5000 {
                return Err(ConfigError::new(format!(
                    "{path}.hold_ms: expected 0..=5000, got {}",
                    ra.hold_ms
                )));
            }
            let mode = match ra.mode.as_str() {
                "absolute" => AxisMode::Absolute,
                "relative" => AxisMode::Relative,
                other => {
                    return Err(ConfigError::new(format!(
                        "{path}.mode: expected \"absolute\" or \"relative\", got {other:?}"
                    )));
                }
            };
            let step_pct = finite_range(&format!("{path}.step_pct"), ra.step_pct, 0.1, 50.0)?;
            let action = match ra.action.as_str() {
                "command" => AxisAction::Command,
                "media_seek" => AxisAction::MediaSeek,
                other => {
                    return Err(ConfigError::new(format!(
                        "{path}.action: expected \"command\" or \"media_seek\", got {other:?}"
                    )));
                }
            };
            let on_leave = match ra.on_leave.as_str() {
                "continue" => AxisOnLeave::Continue,
                "cancel" => AxisOnLeave::Cancel,
                "undo" => AxisOnLeave::Undo,
                other => {
                    return Err(ConfigError::new(format!(
                        "{path}.on_leave: expected \"continue\", \"cancel\", or \"undo\", got {other:?}"
                    )));
                }
            };
            if on_leave == AxisOnLeave::Undo && action != AxisAction::MediaSeek {
                return Err(ConfigError::new(format!(
                    "{path}.on_leave: \"undo\" is only valid when action = \"media_seek\""
                )));
            }
            let (command, seek_step_ms) = match action {
                AxisAction::Command => {
                    if ra.seek_step_ms.is_some() {
                        return Err(ConfigError::new(format!(
                            "{path}.seek_step_ms: only valid when action = \"media_seek\" and mode = \"relative\""
                        )));
                    }
                    let Some(command) = ra.command else {
                        return Err(ConfigError::new(format!(
                            "{path}.command: required when action = \"command\""
                        )));
                    };
                    validate_text(&format!("{path}.command"), &command, usize::MAX)?;
                    (command, None)
                }
                AxisAction::MediaSeek => {
                    if ra.command.is_some() {
                        return Err(ConfigError::new(format!(
                            "{path}.command: not allowed when action = \"media_seek\""
                        )));
                    }
                    if mode == AxisMode::Absolute && ra.seek_step_ms.is_some() {
                        return Err(ConfigError::new(format!(
                            "{path}.seek_step_ms: only valid in relative mode"
                        )));
                    }
                    let seek_step = if mode == AxisMode::Relative {
                        let v = ra.seek_step_ms.unwrap_or(5000);
                        if !(100..=60000).contains(&v) {
                            return Err(ConfigError::new(format!(
                                "{path}.seek_step_ms: expected 100..=60000, got {v}"
                            )));
                        }
                        Some(v)
                    } else {
                        None
                    };
                    (String::new(), seek_step)
                }
            };
            let label = ra.label.unwrap_or_else(|| ra.name.clone());
            validate_text(&format!("{path}.label"), &label, 80)?;
            axes.push(Axis {
                name: ra.name,
                zone: ra.zone,
                axis,
                fingers: ra.fingers,
                hold_ms: ra.hold_ms,
                mode,
                step_pct,
                invert: ra.invert,
                label,
                overlay: ra.overlay,
                action,
                on_leave,
                seek_step_ms,
                command,
            });
        }

        // Docks.
        if raw.docks.len() > 16 {
            return Err(ConfigError::new(format!(
                "docks: at most 16 docks are allowed, got {}",
                raw.docks.len()
            )));
        }
        let mut docks = Vec::new();
        for (i, rd) in raw.docks.into_iter().enumerate() {
            let path = format!("docks[{i}]");
            validate_text(&format!("{path}.name"), &rd.name, 80)?;
            if !dock_names.insert(rd.name.clone()) {
                return Err(ConfigError::new(format!(
                    "{path}.name: duplicate dock name {:?}",
                    rd.name
                )));
            }
            if !zones.contains_key(&rd.zone) {
                return Err(ConfigError::new(format!(
                    "{path}.zone: unknown zone {:?}",
                    rd.zone
                )));
            }
            if !(1..=5).contains(&rd.fingers) {
                return Err(ConfigError::new(format!(
                    "{path}.fingers: expected 1..=5, got {}",
                    rd.fingers
                )));
            }
            if rd.hold_ms > 5000 {
                return Err(ConfigError::new(format!(
                    "{path}.hold_ms: expected 0..=5000, got {}",
                    rd.hold_ms
                )));
            }
            if !(1..=12).contains(&rd.items.len()) {
                return Err(ConfigError::new(format!(
                    "{path}.items: expected 1..=12 items, got {}",
                    rd.items.len()
                )));
            }
            let mut items = Vec::new();
            for (j, it) in rd.items.into_iter().enumerate() {
                validate_text(&format!("{path}.items[{j}].label"), &it.label, usize::MAX)?;
                validate_text(
                    &format!("{path}.items[{j}].command"),
                    &it.command,
                    usize::MAX,
                )?;
                items.push(DockItem {
                    label: it.label,
                    command: it.command,
                });
            }
            docks.push(Dock {
                name: rd.name,
                zone: rd.zone,
                fingers: rd.fingers,
                hold_ms: rd.hold_ms,
                items,
            });
        }

        Ok(Config {
            device,
            engine,
            media,
            zones,
            hud,
            bindings,
            sequences,
            axes,
            docks,
        })
    }
}

/// Default XDG config path via confy: `$XDG_CONFIG_HOME/touchpad-toolkit/config.toml`.
pub fn default_config_path() -> Result<PathBuf, ConfigError> {
    confy::get_configuration_file_path(APP_NAME, CONFIG_NAME)
        .map_err(|e| ConfigError::new(format!("cannot resolve config path: {e}")))
}

/// Validate an existing config file.
pub fn load_config(path: &Path) -> Result<Config, ConfigError> {
    let text = fs::read_to_string(path)
        .map_err(|e| ConfigError::new(format!("cannot read config {}: {e}", path.display())))?;
    Config::parse(&text).map_err(|e| ConfigError::new(format!("{}: {e}", path.display())))
}

/// Write the tracked template to `path`. Returns `true` if a file was written.
pub fn init_config(path: &Path, force: bool) -> Result<bool, ConfigError> {
    if path.exists() && !force {
        return Err(ConfigError::new(format!(
            "config already exists at {} (use --force to overwrite)",
            path.display()
        )));
    }
    write_template(path)?;
    Ok(true)
}

/// Create the default template if `path` is missing (used by `run` on first start).
pub fn ensure_default_config(path: &Path) -> Result<bool, ConfigError> {
    if path.exists() {
        return Ok(false);
    }
    write_template(path)?;
    Ok(true)
}

fn write_template(path: &Path) -> Result<(), ConfigError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| ConfigError::new(format!("cannot create {}: {e}", parent.display())))?;
    }
    fs::write(path, DEFAULT_CONFIG_TEMPLATE)
        .map_err(|e| ConfigError::new(format!("cannot write config {}: {e}", path.display())))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_err(text: &str) -> String {
        Config::parse(text).unwrap_err().to_string()
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "touchpad-toolkit-test-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn tracked_template_parses_with_expected_defaults() {
        let c = Config::parse(Config::template()).unwrap();
        assert_eq!(c.device, DeviceConfig::default());
        assert_eq!(
            c.engine,
            EngineConfig {
                lock_pointer: true,
                ..EngineConfig::default()
            }
        );
        assert_eq!(c.hud, HudConfig::default());
        assert_eq!(c.media, MediaConfig::default());
        assert_eq!(c.zones.len(), 4);
        assert_eq!(c.bindings.len(), 5);
        assert_eq!(c.sequences.len(), 0);
        assert_eq!(c.axes.len(), 3);
        assert_eq!(c.docks.len(), 1);
        assert_eq!(c.axes[0].name, "brightness");
        assert_eq!(c.axes[0].zone, "left-edge");
        assert_eq!(c.axes[0].label, "Brightness");
        assert_eq!(c.axes[0].command, "brightnessctl set {value_pct}%");
        assert_eq!(c.axes[1].name, "volume");
        assert_eq!(c.axes[1].zone, "right-edge");
        assert_eq!(c.axes[1].label, "Volume");
        assert_eq!(
            c.axes[1].command,
            "wpctl set-volume @DEFAULT_AUDIO_SINK@ {value_pct}%"
        );
        let seek = &c.axes[2];
        assert_eq!(seek.name, "seek");
        assert_eq!(seek.zone, "bottom-edge");
        assert_eq!(seek.fingers, 1);
        assert_eq!(seek.action, AxisAction::MediaSeek);
        assert_eq!(seek.mode, AxisMode::Absolute);
        assert_eq!(seek.on_leave, AxisOnLeave::Undo);
        assert!(seek.overlay);
        assert!(seek.command.is_empty());
        assert_eq!(seek.seek_step_ms, None);
        let bottom = &c.zones["bottom-edge"];
        assert_eq!(
            (bottom.x, bottom.y, bottom.w, bottom.h),
            (0.0, 0.88, 1.0, 0.12)
        );
        let left = &c.zones["left-edge"];
        assert_eq!((left.x, left.y, left.w, left.h), (0.0, 0.12, 0.10, 0.76));
        let right = &c.zones["right-edge"];
        assert_eq!(
            (right.x, right.y, right.w, right.h),
            (0.90, 0.12, 0.10, 0.76)
        );
        assert_eq!(c.bindings[0].gesture().to_string(), "3-finger-swipe-left");
        assert_eq!(c.bindings[4].gesture().to_string(), "4-finger-tap");
        assert_eq!(c.docks[0].items.len(), 3);
        let z = &c.zones["top-edge"];
        assert_eq!((z.x, z.y, z.w, z.h), (0.0, 0.0, 1.0, 0.12));
    }

    trait BindingGesture {
        fn gesture(&self) -> Gesture;
    }
    impl BindingGesture for Binding {
        fn gesture(&self) -> Gesture {
            self.trigger.gesture
        }
    }

    #[test]
    fn hud_pad_map_position_validation_and_lavender_default() {
        let c = Config::parse(Config::template()).unwrap();
        assert_eq!((c.hud.pad_map_x, c.hud.pad_map_y), (1.0, 0.0));
        assert_eq!(c.hud.accent, "#b4befe");
        let c = Config::parse("[hud]\npad_map_x = 0.25\npad_map_y = 0.75\n").unwrap();
        assert_eq!((c.hud.pad_map_x, c.hud.pad_map_y), (0.25, 0.75));
        for bad in [
            "pad_map_x = -0.1",
            "pad_map_x = 1.1",
            "pad_map_y = 2.0",
            "pad_map_y = nan",
        ] {
            let err = Config::parse(&format!("[hud]\n{bad}\n"))
                .unwrap_err()
                .to_string();
            assert!(err.contains("pad_map"), "{bad}: {err}");
        }
    }

    #[test]
    fn missing_sections_use_field_defaults_and_empty_lists() {
        let c = Config::parse("").unwrap();
        assert_eq!(c.device, DeviceConfig::default());
        assert_eq!(c.engine, EngineConfig::default());
        assert_eq!(c.hud, HudConfig::default());
        assert!(c.zones.is_empty() && c.bindings.is_empty() && c.sequences.is_empty());
        assert!(c.axes.is_empty() && c.docks.is_empty());
        let c = Config::parse("[engine]\nhold_ms = 300\n[hud]\naccent = \"#AABBCC\"\n").unwrap();
        assert_eq!(c.engine.hold_ms, 300);
        assert_eq!(c.engine.gate_slop_mm, 10.0);
        assert_eq!(c.hud.accent, "#aabbcc");
    }

    #[test]
    fn unknown_fields_and_bad_toml_fail() {
        for bad in [
            "cooldown_ms = 5\n",
            "[engine]\ncooldown_ms = 5\n",
            "[hud]\nfoo = 1\n",
            "[[bindings]]\ngesture = \"tap\"\ncommand = \"x\"\nfoo = 1\n",
            "[[axes]]\nname=\"a\"\nzone=\"z\"\naxis=\"x\"\nfingers=1\nmode=\"absolute\"\ncommand=\"x\"\nfoo=1\n[zones]\nz={rect=[0,0,50,50]}\n",
            "[zones]\nz = { rect = [0,0,50,50], extra = 1 }\n",
            "[[docks]]\nname=\"d\"\nzone=\"z\"\nfingers=3\nhold_ms=0\nitems=[{label=\"a\",command=\"b\",extra=1}]\n[zones]\nz={rect=[0,0,50,50]}\n",
            "[device\n",
        ] {
            assert!(Config::parse(bad).is_err(), "expected error for {bad:?}");
        }
    }

    #[test]
    fn device_validation() {
        assert!(parse_err("[device]\nmode = \"bogus\"\n").contains("device.mode"));
        assert!(parse_err("[device]\nmode = \"name\"\n").contains("device.name"));
        assert!(parse_err("[device]\nmode = \"path\"\npath = \"rel\"\n").contains("absolute"));
        assert!(
            Config::parse("[device]\nmode = \"path\"\npath = \"/dev/input/event13\"\n").is_ok()
        );
        assert!(parse_err("[device]\nwidth_mm = 9.9\n").contains("device.width_mm"));
        assert!(parse_err("[device]\nheight_mm = 501\n").contains("device.height_mm"));
        assert!(Config::parse("[device]\nwidth_mm = nan\n").is_err());
    }

    #[test]
    fn engine_and_hud_ranges_are_strict() {
        for (field, bad, good) in [
            ("swipe_threshold_mm", "0.9", "1.0"),
            ("pinch_threshold_mm", "100.1", "100.0"),
            ("rotate_threshold_deg", "0.0", "180.0"),
            ("tap_slop_mm", "0.4", "0.5"),
            ("hold_slop_mm", "50.1", "50.0"),
            ("gate_slop_mm", "0.1", "0.5"),
        ] {
            assert!(
                parse_err(&format!("[engine]\n{field} = {bad}\n")).contains(field),
                "{field}"
            );
            assert!(
                Config::parse(&format!("[engine]\n{field} = {good}\n")).is_ok(),
                "{field}"
            );
        }
        for (field, bad, good) in [
            ("tap_max_ms", "19", "2000"),
            ("hold_ms", "49", "5000"),
            ("timeout_ms", "60001", "60000"),
        ] {
            assert!(
                parse_err(&format!("[engine]\n{field} = {bad}\n")).contains(field),
                "{field}"
            );
            assert!(
                Config::parse(&format!("[engine]\n{field} = {good}\n")).is_ok(),
                "{field}"
            );
        }
        assert!(parse_err("[hud]\nitem_width = 47\n").contains("hud.item_width"));
        assert!(parse_err("[hud]\nfont_size = 49\n").contains("hud.font_size"));
        assert!(parse_err("[hud]\nbackground = \"red\"\n").contains("hud.background"));
        assert!(parse_err("[hud]\ntext = \"#12345g\"\n").contains("hud.text"));
        assert!(Config::parse("[hud]\nbackground = \"#A1b2C3\"\ntext=\"#000000\"\n").is_ok());
    }

    #[test]
    fn zone_validation() {
        assert!(
            parse_err("[zones]\n\"bad name\" = { rect = [0,0,10,10] }\n").contains("zone names")
        );
        assert!(parse_err("[zones]\nz = { rect = [0,0,0,10] }\n").contains("w > 0"));
        assert!(parse_err("[zones]\nz = { rect = [90,0,20,10] }\n").contains("x + w"));
        assert!(parse_err("[zones]\nz = { rect = [0,95,10,10] }\n").contains("y + h"));
        assert!(parse_err("[zones]\nz = { rect = [-1,0,10,10] }\n").contains("rect[0]"));
        assert!(!parse_err("[zones]\nz = { rect = [0,0,10] }\n").is_empty());
        let mut many = String::from("[zones]\n");
        for i in 0..65 {
            many.push_str(&format!("z{i} = {{ rect = [0,0,1,1] }}\n"));
        }
        assert!(parse_err(&many).contains("at most 64 zones"));
    }

    fn base(zones: &str, extra: &str) -> String {
        format!("[zones]\n{zones}\n{extra}")
    }

    #[test]
    fn binding_validation_and_gates() {
        let z = "top = { rect = [0,0,50,50] }\nbottom = { rect = [0,50,50,50] }";
        let ok = base(
            z,
            "[[bindings]]\ngesture=\"3-finger-swipe-left\"\ncommand=\"echo ok\"\n",
        );
        let c = Config::parse(&ok).unwrap();
        assert_eq!(c.bindings[0].name, "binding-1");
        assert!(c.bindings[0].trigger.zone.is_none() && c.bindings[0].trigger.gate.is_none());

        let gated = base(
            z,
            "[[bindings]]\ngesture=\"2-finger-swipe-left\"\ngate_zone=\"bottom\"\ncommand=\"x\"\n",
        );
        let c = Config::parse(&gated).unwrap();
        assert_eq!(
            c.bindings[0].trigger.gate,
            Some(GateConstraint {
                zone: "bottom".into(),
                fingers: 1
            })
        );

        let errs = [
            (
                base(z, "[[bindings]]\ngesture=\"bogus\"\ncommand=\"x\"\n"),
                "bindings[0].gesture",
            ),
            (
                base(
                    z,
                    "[[bindings]]\ngesture=\"tap\"\nzone=\"nope\"\ncommand=\"x\"\n",
                ),
                "bindings[0].zone",
            ),
            (
                base(
                    z,
                    "[[bindings]]\ngesture=\"tap\"\nend_zone=\"nope\"\ncommand=\"x\"\n",
                ),
                "bindings[0].end_zone",
            ),
            (
                base(
                    z,
                    "[[bindings]]\ngesture=\"tap\"\ngate_zone=\"nope\"\ncommand=\"x\"\n",
                ),
                "bindings[0].gate_zone",
            ),
            (
                base(
                    z,
                    "[[bindings]]\ngesture=\"tap\"\ngate_fingers=1\ncommand=\"x\"\n",
                ),
                "requires gate_zone",
            ),
            (
                base(
                    z,
                    "[[bindings]]\ngesture=\"tap\"\ngate_zone=\"top\"\ngate_fingers=4\ncommand=\"x\"\n",
                ),
                "gate_fingers",
            ),
            (
                base(
                    z,
                    "[[bindings]]\ngesture=\"4-finger-tap\"\ngate_zone=\"top\"\ngate_fingers=2\ncommand=\"x\"\n",
                ),
                "exceeds 5",
            ),
            (
                base(z, "[[bindings]]\ngesture=\"tap\"\ncommand=\"   \"\n"),
                "command",
            ),
            (
                base(
                    z,
                    "[[bindings]]\nname=\"a\"\ngesture=\"tap\"\ncommand=\"x\"\n[[bindings]]\nname=\"a\"\ngesture=\"tap\"\ncommand=\"y\"\n",
                ),
                "duplicate",
            ),
            (base(z, "[[bindings]]\ngesture=\"tap\"\n"), "missing field"),
        ];
        for (text, needle) in errs {
            let e = parse_err(&text);
            assert!(e.contains(needle), "expected {needle:?} in {e:?}");
        }
        // Wildcard with gates is allowed; hold exact 5 + gate 1 fails.
        assert!(
            Config::parse(&base(
                z,
                "[[bindings]]\ngesture=\"tap\"\ngate_zone=\"top\"\ngate_fingers=3\ncommand=\"x\"\n"
            ))
            .is_ok()
        );
        assert!(
            parse_err(&base(
                z,
                "[[bindings]]\ngesture=\"5-finger-hold\"\ngate_zone=\"top\"\ncommand=\"x\"\n"
            ))
            .contains("exceeds 5")
        );
    }

    #[test]
    fn sequence_validation() {
        let z = "top = { rect = [0,0,50,50] }";
        let ok = base(
            z,
            "[[sequences]]\nwindow_ms=900\ncommand=\"echo combo\"\nsteps=[{gesture=\"4-finger-swipe-up\"},{gesture=\"3-finger-swipe-left\",zone=\"top\"}]\n",
        );
        let c = Config::parse(&ok).unwrap();
        assert_eq!(c.sequences[0].name, "sequence-1");
        assert_eq!(
            (c.sequences[0].steps.len(), c.sequences[0].window_ms),
            (2, 900)
        );

        let errs = [
            (
                base(
                    z,
                    "[[sequences]]\nwindow_ms=900\ncommand=\"x\"\nsteps=[{gesture=\"4-finger-tap\"}]\n",
                ),
                "2..=6 steps",
            ),
            (
                base(
                    z,
                    "[[sequences]]\nwindow_ms=49\ncommand=\"x\"\nsteps=[{gesture=\"4-finger-tap\"},{gesture=\"tap\"}]\n",
                ),
                "window_ms",
            ),
            (
                base(
                    z,
                    "[[sequences]]\nwindow_ms=10001\ncommand=\"x\"\nsteps=[{gesture=\"4-finger-tap\"},{gesture=\"tap\"}]\n",
                ),
                "window_ms",
            ),
            (
                base(
                    z,
                    "[[sequences]]\nwindow_ms=900\ncommand=\" \"\nsteps=[{gesture=\"4-finger-tap\"},{gesture=\"tap\"}]\n",
                ),
                "command",
            ),
            (
                base(
                    z,
                    "[[sequences]]\nwindow_ms=900\ncommand=\"x\"\nsteps=[{gesture=\"bad\"},{gesture=\"tap\"}]\n",
                ),
                "steps[0].gesture",
            ),
            (
                base(
                    z,
                    "[[sequences]]\nwindow_ms=900\ncommand=\"x\"\nsteps=[{gesture=\"tap\"},{gesture=\"tap\",zone=\"nope\"}]\n",
                ),
                "steps[1].zone",
            ),
            (
                base(
                    z,
                    "[[sequences]]\nwindow_ms=900\ncommand=\"x\"\nsteps=[{gesture=\"tap\"},{gesture=\"tap\",command=\"y\"}]\n",
                ),
                "unknown field",
            ),
            (
                base(
                    z,
                    "[[sequences]]\nwindow_ms=900\ncommand=\"x\"\nsteps=[{gesture=\"tap\"},{gesture=\"tap\",gate_fingers=1}]\n",
                ),
                "requires gate_zone",
            ),
            (
                base(
                    z,
                    "[[sequences]]\nname=\"dup\"\nwindow_ms=900\ncommand=\"x\"\nsteps=[{gesture=\"tap\"},{gesture=\"tap\"}]\n[[sequences]]\nname=\"dup\"\nwindow_ms=900\ncommand=\"y\"\nsteps=[{gesture=\"tap\"},{gesture=\"tap\"}]\n",
                ),
                "duplicate",
            ),
        ];
        for (text, needle) in errs {
            let e = parse_err(&text);
            assert!(e.contains(needle), "expected {needle:?} in {e:?}");
        }
    }

    #[test]
    fn axis_validation() {
        let z = "bottom = { rect = [0,88,100,12] }";
        let ok = base(
            z,
            "[[axes]]\nname=\"scroll\"\nzone=\"bottom\"\naxis=\"x\"\nfingers=1\nmode=\"relative\"\ncommand=\"echo {steps}\"\n",
        );
        let c = Config::parse(&ok).unwrap();
        let a = &c.axes[0];
        assert_eq!(
            (a.hold_ms, a.step_pct, a.invert, a.overlay, a.label.as_str()),
            (0, 2.0, false, false, "scroll")
        );

        let full = base(
            z,
            "[[axes]]\nname=\"volume\"\nzone=\"bottom\"\naxis=\"y\"\nfingers=3\nmode=\"absolute\"\nhold_ms=150\nstep_pct=1.0\ninvert=true\nlabel=\"Volume\"\noverlay=true\ncommand=\"echo {value_pct}\"\n",
        );
        let c = Config::parse(&full).unwrap();
        let a = &c.axes[0];
        assert_eq!(a.axis, AxisKind::Y);
        assert_eq!(a.mode, AxisMode::Absolute);
        assert!(a.invert && a.overlay);
        assert_eq!((a.label.as_str(), a.hold_ms, a.fingers), ("Volume", 150, 3));

        let errs = [
            (
                base(
                    z,
                    "[[axes]]\nname=\"a\"\nzone=\"nope\"\naxis=\"x\"\nfingers=1\nmode=\"relative\"\ncommand=\"x\"\n",
                ),
                "axes[0].zone",
            ),
            (
                base(
                    z,
                    "[[axes]]\nname=\"a\"\nzone=\"bottom\"\naxis=\"z\"\nfingers=1\nmode=\"relative\"\ncommand=\"x\"\n",
                ),
                "axes[0].axis",
            ),
            (
                base(
                    z,
                    "[[axes]]\nname=\"a\"\nzone=\"bottom\"\naxis=\"x\"\nfingers=0\nmode=\"relative\"\ncommand=\"x\"\n",
                ),
                "axes[0].fingers",
            ),
            (
                base(
                    z,
                    "[[axes]]\nname=\"a\"\nzone=\"bottom\"\naxis=\"x\"\nfingers=1\nmode=\"bogus\"\ncommand=\"x\"\n",
                ),
                "axes[0].mode",
            ),
            (
                base(
                    z,
                    "[[axes]]\nname=\"a\"\nzone=\"bottom\"\naxis=\"x\"\nfingers=1\nmode=\"relative\"\nstep_pct=0.09\ncommand=\"x\"\n",
                ),
                "step_pct",
            ),
            (
                base(
                    z,
                    "[[axes]]\nname=\"a\"\nzone=\"bottom\"\naxis=\"x\"\nfingers=1\nmode=\"relative\"\nhold_ms=5001\ncommand=\"x\"\n",
                ),
                "hold_ms",
            ),
            (
                base(
                    z,
                    "[[axes]]\nname=\"a\"\nzone=\"bottom\"\naxis=\"x\"\nfingers=1\nmode=\"relative\"\nlabel=\" \"\ncommand=\"x\"\n",
                ),
                "label",
            ),
            (
                base(
                    z,
                    "[[axes]]\nname=\"a\"\nzone=\"bottom\"\naxis=\"x\"\nfingers=1\nmode=\"relative\"\ncommand=\"x\"\n[[axes]]\nname=\"a\"\nzone=\"bottom\"\naxis=\"x\"\nfingers=1\nmode=\"relative\"\ncommand=\"y\"\n",
                ),
                "duplicate",
            ),
        ];
        for (text, needle) in errs {
            let e = parse_err(&text);
            assert!(e.contains(needle), "expected {needle:?} in {e:?}");
        }
    }

    #[test]
    fn lock_pointer_defaults_and_roundtrips() {
        let c = Config::parse("").unwrap();
        assert!(c.engine.lock_pointer, "pointer lock is enabled by default");
        let c = Config::parse("[engine]\nlock_pointer=false\n").unwrap();
        assert!(!c.engine.lock_pointer);
        let r = c.validate_roundtrip().unwrap();
        assert!(!r.engine.lock_pointer);
        let tmpl = Config::parse(Config::template()).unwrap();
        assert!(tmpl.engine.lock_pointer);
    }

    #[test]
    fn media_config_and_axis_action_validation() {
        let z = "bottom = { rect = [0,88,100,12] }";
        let ok = base(
            z,
            "[[axes]]\nname=\"seek\"\nzone=\"bottom\"\naxis=\"x\"\nfingers=1\naction=\"media_seek\"\nmode=\"relative\"\non_leave=\"undo\"\n",
        );
        let c = Config::parse(&ok).unwrap();
        assert_eq!(c.media.player, "auto");
        let a = &c.axes[0];
        assert_eq!(a.action, AxisAction::MediaSeek);
        assert_eq!(a.on_leave, AxisOnLeave::Undo);
        assert_eq!(a.seek_step_ms, Some(5000));
        assert!(a.command.is_empty());
        let round = c.validate_roundtrip().unwrap();
        assert_eq!(round.axes[0], *a);
        assert_eq!(round.media, c.media);

        let explicit = base(
            z,
            "[media]\nplayer=\"org.mpris.MediaPlayer2.vlc\"\n[[axes]]\nname=\"s\"\nzone=\"bottom\"\naxis=\"x\"\nfingers=1\naction=\"media_seek\"\nmode=\"relative\"\nseek_step_ms=250\n",
        );
        let c = Config::parse(&explicit).unwrap();
        assert_eq!(c.media.player, "org.mpris.MediaPlayer2.vlc");
        assert_eq!(c.axes[0].seek_step_ms, Some(250));

        let cmd_ok = base(
            z,
            "[[axes]]\nname=\"v\"\nzone=\"bottom\"\naxis=\"x\"\nfingers=1\nmode=\"absolute\"\non_leave=\"cancel\"\ncommand=\"true\"\n",
        );
        let c = Config::parse(&cmd_ok).unwrap();
        assert_eq!(c.axes[0].action, AxisAction::Command);
        assert_eq!(c.axes[0].on_leave, AxisOnLeave::Cancel);
        assert_eq!(c.axes[0].seek_step_ms, None);

        let errs = [
            (base(z, "[media]\nplayer=\"vlc\"\n"), "media.player"),
            (
                base(
                    z,
                    "[[axes]]\nname=\"s\"\nzone=\"bottom\"\naxis=\"x\"\nfingers=1\nmode=\"absolute\"\naction=\"bogus\"\n",
                ),
                "axes[0].action",
            ),
            (
                base(
                    z,
                    "[[axes]]\nname=\"s\"\nzone=\"bottom\"\naxis=\"x\"\nfingers=1\naction=\"media_seek\"\nmode=\"absolute\"\ncommand=\"true\"\n",
                ),
                "not allowed",
            ),
            (
                base(
                    z,
                    "[[axes]]\nname=\"s\"\nzone=\"bottom\"\naxis=\"x\"\nfingers=1\naction=\"media_seek\"\nmode=\"absolute\"\nseek_step_ms=500\n",
                ),
                "seek_step_ms",
            ),
            (
                base(
                    z,
                    "[[axes]]\nname=\"s\"\nzone=\"bottom\"\naxis=\"x\"\nfingers=1\naction=\"media_seek\"\nmode=\"relative\"\nseek_step_ms=50\n",
                ),
                "seek_step_ms",
            ),
            (
                base(
                    z,
                    "[[axes]]\nname=\"s\"\nzone=\"bottom\"\naxis=\"x\"\nfingers=1\naction=\"media_seek\"\nmode=\"relative\"\nseek_step_ms=60001\n",
                ),
                "seek_step_ms",
            ),
            (
                base(
                    z,
                    "[[axes]]\nname=\"s\"\nzone=\"bottom\"\naxis=\"x\"\nfingers=1\nmode=\"absolute\"\ncommand=\"true\"\nseek_step_ms=500\n",
                ),
                "seek_step_ms",
            ),
            (
                base(
                    z,
                    "[[axes]]\nname=\"s\"\nzone=\"bottom\"\naxis=\"x\"\nfingers=1\nmode=\"absolute\"\non_leave=\"undo\"\ncommand=\"true\"\n",
                ),
                "undo",
            ),
        ];
        // Missing command for a command axis is rejected; media without command is fine.
        let missing =
            "[[axes]]\nname=\"s\"\nzone=\"bottom\"\naxis=\"x\"\nfingers=1\nmode=\"absolute\"\n";
        assert!(parse_err(&base(z, missing)).contains("command"));
        let media_no_cmd = "[[axes]]\nname=\"s\"\nzone=\"bottom\"\naxis=\"x\"\nfingers=1\nmode=\"absolute\"\naction=\"media_seek\"\n";
        assert!(Config::parse(&base(z, media_no_cmd)).is_ok());
        for (text, needle) in &errs {
            let e = parse_err(text);
            assert!(e.contains(needle), "expected {needle:?} in {e:?}");
        }
    }

    #[test]
    fn dock_validation() {
        let z = "top = { rect = [0,0,100,12] }";
        let ok = base(
            z,
            "[[docks]]\nname=\"d\"\nzone=\"top\"\nfingers=3\nitems=[{label=\"A\",command=\"a\"},{label=\"B\",command=\"b\"}]\n",
        );
        let c = Config::parse(&ok).unwrap();
        assert_eq!((c.docks[0].hold_ms, c.docks[0].items.len()), (0, 2));

        let errs = [
            (
                base(
                    z,
                    "[[docks]]\nzone=\"top\"\nfingers=3\nitems=[{label=\"A\",command=\"a\"}]\n",
                ),
                "missing field",
            ),
            (
                base(
                    z,
                    "[[docks]]\nname=\"d\"\nzone=\"nope\"\nfingers=3\nitems=[{label=\"A\",command=\"a\"}]\n",
                ),
                "docks[0].zone",
            ),
            (
                base(
                    z,
                    "[[docks]]\nname=\"d\"\nzone=\"top\"\nfingers=6\nitems=[{label=\"A\",command=\"a\"}]\n",
                ),
                "docks[0].fingers",
            ),
            (
                base(
                    z,
                    "[[docks]]\nname=\"d\"\nzone=\"top\"\nfingers=3\nhold_ms=5001\nitems=[{label=\"A\",command=\"a\"}]\n",
                ),
                "hold_ms",
            ),
            (
                base(
                    z,
                    "[[docks]]\nname=\"d\"\nzone=\"top\"\nfingers=3\nitems=[]\n",
                ),
                "1..=12 items",
            ),
            (
                base(
                    z,
                    "[[docks]]\nname=\"d\"\nzone=\"top\"\nfingers=3\nitems=[{label=\"A\",command=\" \"}]\n",
                ),
                "command",
            ),
            (
                base(
                    z,
                    "[[docks]]\nname=\"d\"\nzone=\"top\"\nfingers=3\nitems=[{label=\"A\",command=\"a\"}]\n[[docks]]\nname=\"d\"\nzone=\"top\"\nfingers=3\nitems=[{label=\"A\",command=\"a\"}]\n",
                ),
                "duplicate",
            ),
        ];
        for (text, needle) in errs {
            let e = parse_err(&text);
            assert!(e.contains(needle), "expected {needle:?} in {e:?}");
        }
        let mut thirteen = String::from(
            "[zones]\ntop={rect=[0,0,100,12]}\n[[docks]]\nname=\"d\"\nzone=\"top\"\nfingers=3\nitems=[\n",
        );
        for i in 0..13 {
            thirteen.push_str(&format!("{{label=\"L{i}\",command=\"c\"}},\n"));
        }
        thirteen.push_str("]\n");
        assert!(parse_err(&thirteen).contains("1..=12 items"));
    }

    #[test]
    fn template_init_and_ensure_do_not_overwrite() {
        let dir = temp_dir("init");
        let path = dir.join("nested").join("config.toml");
        assert!(ensure_default_config(&path).unwrap());
        assert_eq!(fs::read_to_string(&path).unwrap(), Config::template());
        assert!(!ensure_default_config(&path).unwrap());
        fs::write(&path, "sentinel").unwrap();
        assert!(
            init_config(&path, false)
                .unwrap_err()
                .to_string()
                .contains("already exists")
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), "sentinel");
        assert!(init_config(&path, true).unwrap());
        assert_eq!(fs::read_to_string(&path).unwrap(), Config::template());
        assert!(load_config(&path).unwrap().zones.contains_key("top-edge"));
        let missing = load_config(&dir.join("missing.toml"))
            .unwrap_err()
            .to_string();
        assert!(missing.contains("cannot read config"));
        fs::remove_dir_all(&dir).unwrap();
    }
}
