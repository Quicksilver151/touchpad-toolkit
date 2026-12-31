//! Canonical gesture grammar and shared gesture identifiers.

use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Direction {
    Right,
    DownRight,
    Down,
    DownLeft,
    Left,
    UpLeft,
    Up,
    UpRight,
}

impl Direction {
    pub const ALL: [Direction; 8] = [
        Direction::Right,
        Direction::DownRight,
        Direction::Down,
        Direction::DownLeft,
        Direction::Left,
        Direction::UpLeft,
        Direction::Up,
        Direction::UpRight,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Direction::Right => "right",
            Direction::DownRight => "down-right",
            Direction::Down => "down",
            Direction::DownLeft => "down-left",
            Direction::Left => "left",
            Direction::UpLeft => "up-left",
            Direction::Up => "up",
            Direction::UpRight => "up-right",
        }
    }

    pub fn is_diagonal(self) -> bool {
        matches!(
            self,
            Direction::DownRight | Direction::DownLeft | Direction::UpLeft | Direction::UpRight
        )
    }

    pub fn from_sector(index: usize) -> Direction {
        Self::ALL[index % 8]
    }
}

impl fmt::Display for Direction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PinchMotion {
    In,
    Out,
    Clockwise,
    Anticlockwise,
}

impl PinchMotion {
    pub fn name(self) -> &'static str {
        match self {
            PinchMotion::In => "in",
            PinchMotion::Out => "out",
            PinchMotion::Clockwise => "clockwise",
            PinchMotion::Anticlockwise => "anticlockwise",
        }
    }

    pub fn is_rotation(self) -> bool {
        matches!(self, PinchMotion::Clockwise | PinchMotion::Anticlockwise)
    }
}

impl fmt::Display for PinchMotion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum GestureKind {
    Swipe(Direction),
    Pinch(PinchMotion),
    /// `delay_ms` is the configured extra hold delay. Classified holds use 0 here and
    /// matching compares the held duration; fired contexts carry the matched delay.
    Hold {
        delay_ms: u64,
    },
    Tap,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Gesture {
    /// `None` is the wildcard ("any count") form.
    pub fingers: Option<u8>,
    pub kind: GestureKind,
}

impl Gesture {
    pub fn new(fingers: Option<u8>, kind: GestureKind) -> Self {
        Self { fingers, kind }
    }

    pub fn hold_delay_ms(&self) -> Option<u64> {
        match self.kind {
            GestureKind::Hold { delay_ms } => Some(delay_ms),
            _ => None,
        }
    }

    pub fn allows_fingers(&self, count: u8) -> bool {
        match self.kind {
            GestureKind::Swipe(_) | GestureKind::Pinch(_) | GestureKind::Tap => {
                (2..=5).contains(&count)
            }
            GestureKind::Hold { .. } => (1..=5).contains(&count),
        }
    }

    pub fn with_fingers(mut self, fingers: u8) -> Self {
        self.fingers = Some(fingers);
        self
    }
}

impl fmt::Display for Gesture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(n) = self.fingers {
            write!(f, "{n}-finger-")?;
        }
        match self.kind {
            GestureKind::Swipe(d) => write!(f, "swipe-{d}"),
            GestureKind::Pinch(p) => write!(f, "pinch-{p}"),
            GestureKind::Tap => f.write_str("tap"),
            GestureKind::Hold { delay_ms: 0 } => f.write_str("hold"),
            GestureKind::Hold { delay_ms } => {
                let secs = delay_ms as f64 / 1000.0;
                let mut s = format!("{secs:.3}");
                while s.ends_with('0') {
                    s.pop();
                }
                if s.ends_with('.') {
                    s.pop();
                }
                write!(f, "hold+{s}")
            }
        }
    }
}

/// Parse canonical gesture strings (see PLAN.md §6.1). Error strings are user-facing.
pub fn parse_gesture(input: &str) -> Result<Gesture, String> {
    let s = input.trim();
    if s.is_empty() {
        return Err("gesture must not be empty".into());
    }
    if s != s.to_ascii_lowercase() || s.contains('_') || s.contains(char::is_whitespace) {
        return Err(format!(
            "invalid gesture {input:?}: use canonical lowercase-hyphen form"
        ));
    }
    let parts: Vec<&str> = s.split('-').collect();
    let (fingers, rest): (Option<u8>, &[&str]) = if parts.len() >= 2 && parts[1] == "finger" {
        let raw = parts[0];
        let n: u8 = raw
            .parse()
            .map_err(|_| format!("invalid finger count {raw:?} in gesture {input:?}"))?;
        if raw.len() != 1 || !(1..=5).contains(&n) {
            return Err(format!(
                "invalid finger count {raw:?} in gesture {input:?}: expected 1..=5"
            ));
        }
        (Some(n), &parts[2..])
    } else {
        (None, &parts[..])
    };
    if rest.is_empty() {
        return Err(format!("invalid gesture {input:?}: missing gesture kind"));
    }
    let kind = match rest[0] {
        "swipe" => {
            let motion = rest[1..].join("-");
            let dir = match motion.as_str() {
                "left" => Direction::Left,
                "right" => Direction::Right,
                "up" => Direction::Up,
                "down" => Direction::Down,
                "up-left" => Direction::UpLeft,
                "up-right" => Direction::UpRight,
                "down-left" => Direction::DownLeft,
                "down-right" => Direction::DownRight,
                _ => {
                    return Err(format!(
                        "invalid swipe motion {motion:?} in gesture {input:?}"
                    ));
                }
            };
            GestureKind::Swipe(dir)
        }
        "pinch" => {
            if rest.len() != 2 {
                return Err(format!("invalid pinch gesture {input:?}"));
            }
            let motion = match rest[1] {
                "in" => PinchMotion::In,
                "out" => PinchMotion::Out,
                "clockwise" => PinchMotion::Clockwise,
                "anticlockwise" => PinchMotion::Anticlockwise,
                other => {
                    return Err(format!(
                        "invalid pinch motion {other:?} in gesture {input:?}"
                    ));
                }
            };
            GestureKind::Pinch(motion)
        }
        "tap" => {
            if rest.len() != 1 {
                return Err(format!("invalid tap gesture {input:?}"));
            }
            GestureKind::Tap
        }
        "hold" => {
            if rest.len() != 1 {
                return Err(format!("invalid hold gesture {input:?}"));
            }
            GestureKind::Hold { delay_ms: 0 }
        }
        tok if tok.starts_with("hold+") => {
            if rest.len() != 1 {
                return Err(format!("invalid hold gesture {input:?}"));
            }
            let raw = &tok[5..];
            let secs: f64 = raw
                .parse()
                .map_err(|_| format!("invalid hold delay {raw:?} in gesture {input:?}"))?;
            if !secs.is_finite() || secs <= 0.0 || secs > 60.0 {
                return Err(format!(
                    "invalid hold delay {raw:?} in gesture {input:?}: expected 0 < seconds <= 60"
                ));
            }
            GestureKind::Hold {
                delay_ms: (secs * 1000.0).round() as u64,
            }
        }
        other => {
            return Err(format!(
                "unsupported gesture kind {other:?} in gesture {input:?}"
            ));
        }
    };
    let gesture = Gesture { fingers, kind };
    if let Some(n) = fingers
        && !gesture.allows_fingers(n)
    {
        let allowed = match kind {
            GestureKind::Hold { .. } => "1..=5",
            _ => "2..=5",
        };
        return Err(format!(
            "invalid finger count {n} for gesture {input:?}: expected {allowed}"
        ));
    }
    Ok(gesture)
}

/// Gate constraint for simultaneous combinations: anchor `fingers` contacts in `zone`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct GateConstraint {
    pub zone: String,
    pub fingers: u8,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_displays_all_forms() {
        let cases = [
            (
                "3-finger-swipe-left",
                Some(3),
                GestureKind::Swipe(Direction::Left),
            ),
            (
                "swipe-up-right",
                None,
                GestureKind::Swipe(Direction::UpRight),
            ),
            (
                "4-finger-swipe-down-left",
                Some(4),
                GestureKind::Swipe(Direction::DownLeft),
            ),
            ("pinch-in", None, GestureKind::Pinch(PinchMotion::In)),
            (
                "2-finger-pinch-clockwise",
                Some(2),
                GestureKind::Pinch(PinchMotion::Clockwise),
            ),
            ("hold", None, GestureKind::Hold { delay_ms: 0 }),
            (
                "3-finger-hold+0.5",
                Some(3),
                GestureKind::Hold { delay_ms: 500 },
            ),
            ("hold+1.25", None, GestureKind::Hold { delay_ms: 1250 }),
            ("4-finger-tap", Some(4), GestureKind::Tap),
            ("tap", None, GestureKind::Tap),
        ];
        for (text, fingers, kind) in cases {
            let g = parse_gesture(text).unwrap_or_else(|e| panic!("{text}: {e}"));
            assert_eq!(g, Gesture { fingers, kind });
            assert_eq!(g.to_string(), text);
        }
    }

    #[test]
    fn rejects_invalid_forms() {
        for bad in [
            "",
            "3-Finger-Swipe-Left",
            "3_finger_swipe_left",
            "swipe",
            "swipe-up-left-right",
            "1-finger-swipe-left",
            "6-finger-swipe-left",
            "1-finger-pinch-in",
            "pinch-clock",
            "2-finger-tap-in",
            "tap-foo",
            "hold+0",
            "hold+-1",
            "hold+nan",
            "hold+61",
            "hold+0.5-extra",
            "3-swipe-left",
            "6-finger-tap",
            "0-finger-hold",
            "6-finger-hold",
            "10-finger-hold",
            "swipe-up left",
        ] {
            assert!(parse_gesture(bad).is_err(), "expected error for {bad:?}");
        }
        assert!(parse_gesture("1-finger-hold").is_ok());
        assert!(parse_gesture("5-finger-pinch-in").is_ok());
    }
}
