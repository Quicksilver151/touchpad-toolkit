//! Normalized rectangular zones on the touchpad surface.
//!
//! Zone coordinates are stored in normalized pad units: x/y are the top-left corner
//! (0..1), w/h are the extents. Config values are percentages (0..=100) and are divided
//! by 100 during validation.

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

impl Point {
    pub fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Zone {
    pub name: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Zone {
    /// Build from percentage coordinates `[x, y, w, h]` (already range-validated).
    pub fn from_percent(name: impl Into<String>, rect: [f64; 4]) -> Self {
        Self {
            name: name.into(),
            x: rect[0] / 100.0,
            y: rect[1] / 100.0,
            w: rect[2] / 100.0,
            h: rect[3] / 100.0,
        }
    }

    /// Boundaries are inclusive on all four sides; overlapping zones are allowed.
    pub fn contains(&self, point: Point) -> bool {
        point.x >= self.x
            && point.x <= self.x + self.w
            && point.y >= self.y
            && point.y <= self.y + self.h
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zone_contains_boundaries_inclusive() {
        let zone = Zone::from_percent("z", [10.0, 20.0, 30.0, 40.0]);
        assert!(zone.contains(Point::new(0.10, 0.20)));
        assert!(zone.contains(Point::new(0.40, 0.60)));
        assert!(zone.contains(Point::new(0.25, 0.40)));
        assert!(!zone.contains(Point::new(0.099, 0.40)));
        assert!(!zone.contains(Point::new(0.25, 0.601)));
    }

    #[test]
    fn overlapping_zones_can_both_contain_a_point() {
        let a = Zone::from_percent("a", [0.0, 0.0, 50.0, 50.0]);
        let b = Zone::from_percent("b", [25.0, 25.0, 50.0, 50.0]);
        let p = Point::new(0.25, 0.25);
        assert!(a.contains(p) && b.contains(p));
    }
}
