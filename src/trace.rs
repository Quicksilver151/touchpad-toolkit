//! Synthetic contact trace parser (PLAN.md §4.7).

use crate::engine::Contact;

#[derive(Debug, Clone, PartialEq)]
pub struct TraceFrame {
    pub t_ms: u64,
    pub contacts: Vec<Contact>,
}

/// Parse a trace: each non-comment line is `<t_ms> [<slot>:<x>:<y>]...`.
pub fn parse_trace(text: &str) -> Result<Vec<TraceFrame>, String> {
    let mut frames = Vec::new();
    let mut last_t: Option<u64> = None;
    for (idx, raw) in text.lines().enumerate() {
        let line_no = idx + 1;
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut tokens = line.split_whitespace();
        let t_raw = tokens.next().unwrap();
        let t_ms: u64 = t_raw
            .parse()
            .map_err(|_| format!("line {line_no}: invalid timestamp {t_raw:?}"))?;
        if let Some(prev) = last_t
            && t_ms < prev
        {
            return Err(format!(
                "line {line_no}: timestamp {t_ms} is earlier than previous {prev}"
            ));
        }
        last_t = Some(t_ms);
        let mut contacts: Vec<Contact> = Vec::new();
        for tok in tokens {
            let mut parts = tok.split(':');
            let (Some(slot_s), Some(x_s), Some(y_s), None) =
                (parts.next(), parts.next(), parts.next(), parts.next())
            else {
                return Err(format!(
                    "line {line_no}: expected slot:x:y contact, got {tok:?}"
                ));
            };
            let slot: u16 = slot_s
                .parse()
                .map_err(|_| format!("line {line_no}: invalid slot {slot_s:?}"))?;
            if slot > 63 {
                return Err(format!("line {line_no}: slot {slot} out of range 0..=63"));
            }
            let x: f64 = x_s
                .parse()
                .map_err(|_| format!("line {line_no}: invalid x coordinate {x_s:?}"))?;
            let y: f64 = y_s
                .parse()
                .map_err(|_| format!("line {line_no}: invalid y coordinate {y_s:?}"))?;
            if !x.is_finite() || !(0.0..=1.0).contains(&x) {
                return Err(format!(
                    "line {line_no}: x coordinate {x_s:?} outside 0..=1"
                ));
            }
            if !y.is_finite() || !(0.0..=1.0).contains(&y) {
                return Err(format!(
                    "line {line_no}: y coordinate {y_s:?} outside 0..=1"
                ));
            }
            if contacts.iter().any(|c| c.slot == slot) {
                return Err(format!("line {line_no}: duplicate slot {slot}"));
            }
            contacts.push(Contact::new(slot, slot as i32, x, y));
        }
        frames.push(TraceFrame { t_ms, contacts });
    }
    Ok(frames)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_trace() {
        let text = "\
# t_ms  slot:x:y
0      0:0.10:0.05 1:0.50:0.05 2:0.90:0.05
50     0:0.08:0.05 1:0.48:0.05

120
120
";
        let f = parse_trace(text).unwrap();
        assert_eq!(f.len(), 4);
        assert_eq!(f[0].t_ms, 0);
        assert_eq!(f[0].contacts.len(), 3);
        assert_eq!(f[0].contacts[0], Contact::new(0, 0, 0.10, 0.05));
        assert_eq!(f[1].contacts.len(), 2);
        assert!(f[2].contacts.is_empty() && f[3].contacts.is_empty());
        assert_eq!(f[3].t_ms, 120);
    }

    #[test]
    fn rejects_invalid_lines_with_line_numbers() {
        let bad = [
            ("abc\n", "line 1"),
            ("10 0:0.5:0.5\n5\n", "earlier than previous"),
            ("0 64:0.5:0.5\n", "out of range"),
            ("0 -1:0.5:0.5\n", "invalid slot"),
            ("0 0:1.1:0.5\n", "outside 0..=1"),
            ("0 0:0.5:nan\n", "outside 0..=1"),
            ("0 0:0.5\n", "expected slot:x:y"),
            ("0 0:0.5:0.5:1\n", "expected slot:x:y"),
            ("0 0:0.5:0.5 0:0.6:0.5\n", "duplicate slot"),
        ];
        for (text, needle) in bad {
            let e = parse_trace(text).unwrap_err();
            assert!(e.contains(needle), "expected {needle:?} in {e:?}");
        }
    }
}
