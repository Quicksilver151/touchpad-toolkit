//! Pure deterministic gesture, combination, and inline-control engine (PLAN.md §6).

use std::collections::{BTreeMap, BTreeSet};

use crate::config::{Axis, AxisAction, AxisKind, AxisMode, AxisOnLeave, Config, Dock, Trigger};
use crate::gesture::{Direction, GateConstraint, Gesture, GestureKind, PinchMotion};
use crate::zones::{Point, Zone};

const EPS: f64 = 1e-9;

#[derive(Debug, Clone, PartialEq)]
pub struct Contact {
    pub slot: u16,
    pub id: i32,
    pub x: f64,
    pub y: f64,
}

impl Contact {
    pub fn new(slot: u16, id: i32, x: f64, y: f64) -> Self {
        Self { slot, id, x, y }
    }
    fn point(&self) -> Point {
        Point::new(self.x, self.y)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RecognizedGesture {
    pub kind: GestureKind,
    /// Active (non-gate) finger count.
    pub fingers: u8,
    pub gate: Option<GateConstraint>,
    pub start_centroid: Point,
    pub end_centroid: Point,
    pub dx_mm: f64,
    pub dy_mm: f64,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FiredContext {
    /// Actual canonical gesture including active fingers and matched hold delay.
    pub gesture: Gesture,
    pub fingers: u8,
    pub zone: Option<String>,
    pub end_zone: Option<String>,
    pub dx_mm: f64,
    pub dy_mm: f64,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AxisUpdate {
    pub value: f64,
    pub value_pct: f64,
    pub steps: u32,
    pub delta_steps: i64,
    pub delta_pct: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Output {
    BindingFired {
        binding: usize,
        context: FiredContext,
    },
    SequenceFired {
        sequence: usize,
        context: FiredContext,
    },
    DockOpened {
        dock: usize,
        item: usize,
    },
    DockSelectionChanged {
        dock: usize,
        item: usize,
    },
    DockCommitted {
        dock: usize,
        item: usize,
    },
    DockClosed {
        dock: usize,
        committed: bool,
    },
    AxisOpened {
        axis: usize,
        value: f64,
        value_pct: f64,
        overlay: bool,
    },
    AxisChanged {
        axis: usize,
        update: AxisUpdate,
    },
    AxisClosed {
        axis: usize,
        committed: bool,
    },
    AxisLeft {
        axis: usize,
        undo: bool,
    },
}

#[derive(Debug, Clone)]
struct GateState {
    constraint: GateConstraint,
    gate_starts: Vec<Contact>,
    rotation_rad: f64,
    valid: bool,
}

#[derive(Debug, Clone, Copy)]
enum ControlKind {
    Dock(usize),
    Axis(usize),
}

#[derive(Debug, Clone, Copy)]
struct PendingControl {
    kind: ControlKind,
    deadline_ms: u64,
}

#[derive(Debug, Clone)]
struct Tracking {
    total: usize,
    start_ms: u64,
    start_contacts: Vec<Contact>,
    last_contacts: Vec<Contact>,
    last_ms: u64,
    rotation_ungated: f64,
    gates: Vec<GateState>,
    pending: Option<PendingControl>,
}

#[derive(Debug, Clone)]
struct OwnedDock {
    index: usize,
    selected: usize,
}

#[derive(Debug, Clone)]
struct OwnedAxis {
    index: usize,
    last_value: f64,
    accumulator: f64,
    last_bucket: Option<i64>,
}

#[derive(Debug, Clone)]
enum State {
    Idle,
    Tracking(Tracking),
    Suppressed,
    DockOwned(OwnedDock),
    AxisOwned(OwnedAxis),
}

#[derive(Debug, Clone)]
pub struct Engine {
    config: Config,
    pad_w: f64,
    pad_h: f64,
    state: State,
    seq_progress: Vec<(usize, u64)>,
    axis_values: Vec<f64>,
}

fn centroid(contacts: &[Contact]) -> Option<Point> {
    if contacts.is_empty() {
        return None;
    }
    let n = contacts.len() as f64;
    Some(Point::new(
        contacts.iter().map(|c| c.x).sum::<f64>() / n,
        contacts.iter().map(|c| c.y).sum::<f64>() / n,
    ))
}

fn angle_delta(a: f64, b: f64) -> f64 {
    let mut d = b - a;
    while d > std::f64::consts::PI {
        d -= 2.0 * std::f64::consts::PI;
    }
    while d <= -std::f64::consts::PI {
        d += 2.0 * std::f64::consts::PI;
    }
    d
}

fn sorted_by_id(mut contacts: Vec<Contact>) -> Vec<Contact> {
    contacts.sort_by_key(|c| c.id);
    contacts
}

impl Engine {
    pub fn new(config: Config, pad_width_mm: f64, pad_height_mm: f64) -> Self {
        let seq_progress = vec![(0usize, 0u64); config.sequences.len()];
        let axis_values = vec![0.5; config.axes.len()];
        Self {
            config,
            pad_w: pad_width_mm,
            pad_h: pad_height_mm,
            state: State::Idle,
            seq_progress,
            axis_values,
        }
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    pub fn is_idle(&self) -> bool {
        matches!(self.state, State::Idle)
    }

    /// True while this device is using (or could be about to use) a configured
    /// axis/dock or a non-tap gesture, so the session can confine the X11 pointer.
    pub fn wants_pointer_lock(&self) -> bool {
        match &self.state {
            State::AxisOwned(_) | State::DockOwned(_) => true,
            State::Tracking(tr) => tr.pending.is_some() || self.tracking_may_gesture(tr),
            State::Idle | State::Suppressed => false,
        }
    }

    fn tracking_may_gesture(&self, tr: &Tracking) -> bool {
        if tr.total == 0 {
            return false;
        }
        for trigger in self.consumers() {
            // Pure taps do not move the pointer; everything else (swipe/pinch/hold)
            // can be a gesture in progress from candidate start.
            if matches!(trigger.gesture.kind, GestureKind::Tap) {
                continue;
            }
            let (active_count, start) = if let Some(gate) = &trigger.gate {
                let Some(gs) = tr
                    .gates
                    .iter()
                    .find(|gs| gs.valid && &gs.constraint == gate)
                else {
                    continue;
                };
                let gate_ids: BTreeSet<i32> = gs.gate_starts.iter().map(|c| c.id).collect();
                let active: Vec<Contact> = tr
                    .start_contacts
                    .iter()
                    .filter(|c| !gate_ids.contains(&c.id))
                    .cloned()
                    .collect();
                let Some(c) = centroid(&active) else { continue };
                (active.len(), c)
            } else {
                let Some(c) = centroid(&tr.start_contacts) else {
                    continue;
                };
                (tr.start_contacts.len(), c)
            };
            if active_count == 0 || active_count > 5 {
                continue;
            }
            if let Some(n) = trigger.gesture.fingers
                && n as usize != active_count
            {
                continue;
            }
            if let Some(zone) = &trigger.zone
                && !self.zone_contains(zone, start)
            {
                continue;
            }
            return true;
        }
        false
    }

    fn mm(&self, dx: f64, dy: f64) -> (f64, f64) {
        (dx * self.pad_w, dy * self.pad_h)
    }

    fn zone_contains(&self, name: &str, p: Point) -> bool {
        self.config.zones.get(name).is_some_and(|z| z.contains(p))
    }

    fn gate_zone(&self, name: &str) -> Option<&Zone> {
        self.config.zones.get(name)
    }

    fn gate_constraints(&self) -> BTreeSet<GateConstraint> {
        let mut set = BTreeSet::new();
        let mut add = |t: &Trigger| {
            if let Some(g) = &t.gate {
                set.insert(g.clone());
            }
        };
        for b in &self.config.bindings {
            add(&b.trigger);
        }
        for s in &self.config.sequences {
            for st in &s.steps {
                add(st);
            }
        }
        set
    }

    fn consumers(&self) -> impl Iterator<Item = &Trigger> {
        self.config
            .bindings
            .iter()
            .map(|b| &b.trigger)
            .chain(self.config.sequences.iter().flat_map(|s| s.steps.iter()))
    }

    fn feature_enabled(
        &self,
        gate: Option<&GateConstraint>,
        fingers: u8,
        pred: impl Fn(GestureKind) -> bool,
    ) -> bool {
        self.consumers().any(|t| {
            t.gate.as_ref() == gate
                && t.gesture.fingers.is_none_or(|n| n == fingers)
                && pred(t.gesture.kind)
        })
    }

    fn make_gate_states(&self, contacts: &[Contact]) -> Vec<GateState> {
        let total = contacts.len();
        let mut states = Vec::new();
        for constraint in self.gate_constraints() {
            let Some(zone) = self.gate_zone(&constraint.zone) else {
                continue;
            };
            let inside: Vec<Contact> = contacts
                .iter()
                .filter(|c| zone.contains(c.point()))
                .cloned()
                .collect();
            let k = constraint.fingers as usize;
            if inside.len() == k && total > k {
                states.push(GateState {
                    constraint,
                    gate_starts: inside,
                    rotation_rad: 0.0,
                    valid: true,
                });
            }
        }
        states
    }

    fn update_full_frame(
        tracking: &mut Tracking,
        contacts: &[Contact],
        pad_w: f64,
        pad_h: f64,
        pad_zone: &BTreeMap<String, Zone>,
        gate_slop_mm: f64,
        tap_slop_mm: f64,
    ) {
        // Rotation and gate validity relative to the previous full-count frame.
        let prev = tracking.last_contacts.clone();
        let none = BTreeSet::new();
        if contacts.len() >= 2 {
            tracking.rotation_ungated +=
                rotation_delta_with(prev.as_slice(), contacts, &none, pad_w, pad_h);
        }
        let mut removed = Vec::new();
        for (i, gate) in tracking.gates.iter_mut().enumerate() {
            if !gate.valid {
                continue;
            }
            let gate_ids: BTreeSet<i32> = gate.gate_starts.iter().map(|c| c.id).collect();
            let Some(zone) = pad_zone.get(&gate.constraint.zone) else {
                gate.valid = false;
                removed.push(i);
                continue;
            };
            let mut ok = true;
            for gs in &gate.gate_starts {
                let Some(now) = contacts.iter().find(|c| c.id == gs.id) else {
                    ok = false;
                    break;
                };
                let (dx, dy) = ((now.x - gs.x) * pad_w, (now.y - gs.y) * pad_h);
                if dx.hypot(dy) > gate_slop_mm + EPS || !zone.contains(now.point()) {
                    ok = false;
                    break;
                }
            }
            if !ok {
                gate.valid = false;
                removed.push(i);
                continue;
            }
            let curr_active: Vec<Contact> = contacts
                .iter()
                .filter(|c| !gate_ids.contains(&c.id))
                .cloned()
                .collect();
            let prev_active: Vec<Contact> = prev
                .iter()
                .filter(|c| !gate_ids.contains(&c.id))
                .cloned()
                .collect();
            if curr_active.len() >= 2 {
                gate.rotation_rad +=
                    rotation_delta_with(&prev_active, &curr_active, &none, pad_w, pad_h);
            }
        }
        tracking.gates.retain(|g| g.valid);

        // Pending control drift cancellation.
        if let Some(pending) = tracking.pending {
            let mut drift = 0.0f64;
            for c in contacts {
                let Some(s) = tracking.start_contacts.iter().find(|x| x.id == c.id) else {
                    drift = f64::INFINITY;
                    break;
                };
                let (dx, dy) = ((c.x - s.x) * pad_w, (c.y - s.y) * pad_h);
                drift = drift.max(dx.hypot(dy));
            }
            if drift > tap_slop_mm + EPS {
                tracking.pending = None;
            } else {
                let _ = pending;
            }
        }
        tracking.last_contacts = sorted_by_id(contacts.to_vec());
        tracking.last_ms = 0; // overwritten by caller
    }

    fn classify(
        &self,
        tracking: &Tracking,
        gate: Option<&GateConstraint>,
        gate_states: Option<&GateState>,
        now: u64,
    ) -> Option<RecognizedGesture> {
        let start_contacts: Vec<Contact> = match gate {
            None => tracking.start_contacts.clone(),
            Some(_) => {
                let gs = gate_states?;
                let ids: BTreeSet<i32> = gs.gate_starts.iter().map(|c| c.id).collect();
                tracking
                    .start_contacts
                    .iter()
                    .filter(|c| !ids.contains(&c.id))
                    .cloned()
                    .collect()
            }
        };
        let end_contacts: Vec<Contact> = match gate {
            None => tracking.last_contacts.clone(),
            Some(_) => {
                let gs = gate_states?;
                let ids: BTreeSet<i32> = gs.gate_starts.iter().map(|c| c.id).collect();
                tracking
                    .last_contacts
                    .iter()
                    .filter(|c| !ids.contains(&c.id))
                    .cloned()
                    .collect()
            }
        };
        let p = start_contacts.len();
        if p == 0 || p > 5 || end_contacts.len() != p {
            return None;
        }
        let fingers = p as u8;
        let start_c = centroid(&start_contacts)?;
        let end_c = centroid(&end_contacts)?;
        let (dx_mm, dy_mm) = self.mm(end_c.x - start_c.x, end_c.y - start_c.y);
        let distance = dx_mm.hypot(dy_mm);
        let duration_ms = now.saturating_sub(tracking.start_ms);

        let mut drift = 0.0f64;
        for c in &end_contacts {
            let Some(s) = start_contacts.iter().find(|x| x.id == c.id) else {
                drift = f64::INFINITY;
                break;
            };
            let (dx, dy) = self.mm(c.x - s.x, c.y - s.y);
            drift = drift.max(dx.hypot(dy));
        }

        let rotation_rad = match gate {
            None => tracking.rotation_ungated,
            Some(_) => gate_states?.rotation_rad,
        };
        let rotation_deg = rotation_rad.to_degrees();

        let spread_delta = if p >= 2 {
            spread_mm(&end_contacts, self.pad_w, self.pad_h)
                - spread_mm(&start_contacts, self.pad_w, self.pad_h)
        } else {
            0.0
        };

        let kind = if duration_ms >= self.config.engine.hold_ms
            && drift <= self.config.engine.hold_slop_mm + EPS
        {
            Some(GestureKind::Hold { delay_ms: 0 })
        } else {
            let mut selected = None;
            if fingers >= 2
                && duration_ms <= self.config.engine.tap_max_ms
                && drift <= self.config.engine.tap_slop_mm + EPS
            {
                selected = Some(GestureKind::Tap);
            }
            if selected.is_none() && fingers >= 2 {
                let rotate_enabled = self.feature_enabled(
                    gate,
                    fingers,
                    |k| matches!(k, GestureKind::Pinch(p) if p.is_rotation()),
                );
                let diagonal_enabled = self.feature_enabled(
                    gate,
                    fingers,
                    |k| matches!(k, GestureKind::Swipe(d) if d.is_diagonal()),
                );
                if rotate_enabled
                    && rotation_deg.abs() >= self.config.engine.rotate_threshold_deg - EPS
                {
                    selected = Some(GestureKind::Pinch(if rotation_deg > 0.0 {
                        PinchMotion::Clockwise
                    } else {
                        PinchMotion::Anticlockwise
                    }));
                } else if spread_delta.abs() >= self.config.engine.pinch_threshold_mm - EPS {
                    selected = Some(GestureKind::Pinch(if spread_delta > 0.0 {
                        PinchMotion::Out
                    } else {
                        PinchMotion::In
                    }));
                } else if distance >= self.config.engine.swipe_threshold_mm - EPS {
                    let dir = if diagonal_enabled {
                        let sector =
                            (dy_mm.atan2(dx_mm) / std::f64::consts::FRAC_PI_4).round() as i64;
                        Direction::from_sector(sector.rem_euclid(8) as usize)
                    } else if dx_mm.abs() >= dy_mm.abs() - EPS {
                        if dx_mm > 0.0 {
                            Direction::Right
                        } else {
                            Direction::Left
                        }
                    } else if dy_mm > 0.0 {
                        Direction::Down
                    } else {
                        Direction::Up
                    };
                    selected = Some(GestureKind::Swipe(dir));
                }
            }
            selected
        }?;

        if !matches!(kind, GestureKind::Hold { .. })
            && self.config.engine.timeout_ms > 0
            && duration_ms > self.config.engine.timeout_ms
        {
            return None;
        }

        Some(RecognizedGesture {
            kind,
            fingers,
            gate: gate.cloned(),
            start_centroid: start_c,
            end_centroid: end_c,
            dx_mm,
            dy_mm,
            duration_ms,
        })
    }

    fn trigger_matches(&self, trigger: &Trigger, g: &RecognizedGesture) -> bool {
        if trigger.gate != g.gate {
            return false;
        }
        if let Some(n) = trigger.gesture.fingers
            && n != g.fingers
        {
            return false;
        }
        match (trigger.gesture.kind, g.kind) {
            (GestureKind::Hold { delay_ms }, GestureKind::Hold { .. }) => {
                if delay_ms > g.duration_ms {
                    return false;
                }
            }
            (a, b) if a == b => {}
            _ => return false,
        }
        if let Some(z) = &trigger.zone
            && !self.zone_contains(z, g.start_centroid)
        {
            return false;
        }
        if let Some(z) = &trigger.end_zone
            && !self.zone_contains(z, g.end_centroid)
        {
            return false;
        }
        true
    }

    fn actionable(&self, g: &RecognizedGesture) -> bool {
        self.consumers().any(|t| self.trigger_matches(t, g))
    }

    fn context(&self, g: &RecognizedGesture, trigger: &Trigger) -> FiredContext {
        let kind = match (g.kind, trigger.gesture.kind) {
            (GestureKind::Hold { .. }, GestureKind::Hold { delay_ms }) => {
                GestureKind::Hold { delay_ms }
            }
            (k, _) => k,
        };
        FiredContext {
            gesture: Gesture {
                fingers: Some(g.fingers),
                kind,
            },
            fingers: g.fingers,
            zone: trigger.zone.clone(),
            end_zone: trigger.end_zone.clone(),
            dx_mm: g.dx_mm,
            dy_mm: g.dy_mm,
            duration_ms: g.duration_ms,
        }
    }

    fn choose_gesture(&self, now: u64) -> Option<RecognizedGesture> {
        let State::Tracking(tr) = &self.state else {
            return None;
        };
        let mut gated: Vec<RecognizedGesture> = Vec::new();
        for gs in &tr.gates {
            if !gs.valid {
                continue;
            }
            if let Some(g) = self.classify(tr, Some(&gs.constraint), Some(gs), now)
                && self.actionable(&g)
            {
                gated.push(g);
            }
        }
        if !gated.is_empty() {
            gated.sort_by(|a, b| {
                let ga = a.gate.as_ref().unwrap();
                let gb = b.gate.as_ref().unwrap();
                gb.fingers
                    .cmp(&ga.fingers)
                    .then_with(|| ga.zone.cmp(&gb.zone))
            });
            return gated.into_iter().next();
        }
        self.classify(tr, None, None, now)
    }

    fn select_binding(&self, g: &RecognizedGesture) -> Option<usize> {
        let mut candidates: Vec<usize> = self
            .config
            .bindings
            .iter()
            .enumerate()
            .filter(|(_, b)| self.trigger_matches(&b.trigger, g))
            .map(|(i, _)| i)
            .collect();
        if candidates.is_empty() {
            return None;
        }
        let spec = |t: &Trigger| {
            (
                t.gesture.fingers.is_some() as u8,
                t.zone.is_some() as u8,
                t.end_zone.is_some() as u8,
            )
        };
        if matches!(g.kind, GestureKind::Hold { .. }) {
            let max_delay = candidates
                .iter()
                .map(|&i| {
                    self.config.bindings[i]
                        .trigger
                        .gesture
                        .hold_delay_ms()
                        .unwrap_or(0)
                })
                .max()
                .unwrap_or(0);
            candidates.retain(|&i| {
                self.config.bindings[i]
                    .trigger
                    .gesture
                    .hold_delay_ms()
                    .unwrap_or(0)
                    == max_delay
            });
        }
        let mut best = candidates[0];
        for &i in &candidates[1..] {
            if spec(&self.config.bindings[i].trigger) > spec(&self.config.bindings[best].trigger) {
                best = i;
            }
        }
        Some(best)
    }

    fn process_gesture(&mut self, g: RecognizedGesture, now: u64) -> Vec<Output> {
        let mut completed: Vec<(usize, usize)> = Vec::new();
        for i in 0..self.config.sequences.len() {
            let n = self.config.sequences[i].steps.len();
            let window = self.config.sequences[i].window_ms;
            let (p0, last) = self.seq_progress[i];
            let p = if p0 > 0 && now.saturating_sub(last) > window {
                0
            } else {
                p0
            };
            let next_matches =
                p > 0 && self.trigger_matches(&self.config.sequences[i].steps[p], &g);
            let first_matches = self.trigger_matches(&self.config.sequences[i].steps[0], &g);
            let p2 = if next_matches {
                p + 1
            } else if first_matches {
                1
            } else {
                0
            };
            if p2 == n {
                completed.push((i, n - 1));
                self.seq_progress[i] = (0, 0);
            } else if p2 > 0 {
                self.seq_progress[i] = (p2, now);
            } else {
                self.seq_progress[i] = (0, 0);
            }
        }
        if !completed.is_empty() {
            let &(seq_idx, final_step) = completed
                .iter()
                .max_by(|a, b| {
                    self.config.sequences[a.0]
                        .steps
                        .len()
                        .cmp(&self.config.sequences[b.0].steps.len())
                        .then_with(|| b.0.cmp(&a.0))
                })
                .unwrap();
            for &(i, _) in &completed {
                self.seq_progress[i] = (0, 0);
            }
            let trigger = &self.config.sequences[seq_idx].steps[final_step];
            let context = self.context(&g, trigger);
            return vec![Output::SequenceFired {
                sequence: seq_idx,
                context,
            }];
        }
        if let Some(binding) = self.select_binding(&g) {
            let context = self.context(&g, &self.config.bindings[binding].trigger);
            return vec![Output::BindingFired { binding, context }];
        }
        Vec::new()
    }

    fn complete_tracking(&mut self, now: u64) -> Vec<Output> {
        let g = self.choose_gesture(now);
        match g {
            Some(g) => self.process_gesture(g, now),
            None => Vec::new(),
        }
    }

    fn match_control(&self, contacts: &[Contact]) -> Option<(ControlKind, u64)> {
        let total = contacts.len();
        let c = centroid(contacts)?;
        for (i, d) in self.config.docks.iter().enumerate() {
            if d.fingers as usize == total && self.zone_contains(&d.zone, c) {
                return Some((ControlKind::Dock(i), d.hold_ms));
            }
        }
        for (i, a) in self.config.axes.iter().enumerate() {
            if a.fingers as usize == total && self.zone_contains(&a.zone, c) {
                return Some((ControlKind::Axis(i), a.hold_ms));
            }
        }
        None
    }

    fn dock_selection(dock: &Dock, contacts: &[Contact]) -> Option<usize> {
        let c = centroid(contacts)?;
        let n = dock.items.len();
        Some(((c.x.clamp(0.0, 1.0) * n as f64).floor() as usize).min(n - 1))
    }

    fn axis_effective_value(&self, axis: &Axis, contacts: &[Contact]) -> Option<f64> {
        let c = centroid(contacts)?;
        let z = self.gate_zone(&axis.zone)?;
        let raw = match axis.axis {
            AxisKind::X => (c.x - z.x) / z.w,
            AxisKind::Y => (c.y - z.y) / z.h,
        }
        .clamp(0.0, 1.0);
        Some(if axis.invert { 1.0 - raw } else { raw })
    }

    fn quantize_absolute(axis: &Axis, value: f64) -> (i64, f64, f64) {
        let max_index = (100.0 / axis.step_pct + EPS).floor();
        let bucket = (value * 100.0 / axis.step_pct)
            .round()
            .clamp(0.0, max_index) as i64;
        let value_pct = bucket as f64 * axis.step_pct;
        (bucket, value_pct / 100.0, value_pct)
    }

    fn open_control(&mut self, kind: ControlKind, contacts: &[Contact], _now: u64) -> Vec<Output> {
        match kind {
            ControlKind::Dock(i) => {
                let Some(sel) = Self::dock_selection(&self.config.docks[i], contacts) else {
                    return Vec::new();
                };
                self.state = State::DockOwned(OwnedDock {
                    index: i,
                    selected: sel,
                });
                vec![Output::DockOpened { dock: i, item: sel }]
            }
            ControlKind::Axis(i) => {
                let Some(value) = self.axis_effective_value(&self.config.axes[i], contacts) else {
                    return Vec::new();
                };
                let axis = &self.config.axes[i];
                let mut outs = Vec::new();
                if axis.mode == AxisMode::Absolute {
                    let (bucket, q_value, q_pct) = Self::quantize_absolute(axis, value);
                    outs.push(Output::AxisOpened {
                        axis: i,
                        value: q_value,
                        value_pct: q_pct,
                        overlay: axis.overlay,
                    });
                    outs.push(Output::AxisChanged {
                        axis: i,
                        update: AxisUpdate {
                            value: q_value,
                            value_pct: q_pct,
                            steps: 1,
                            delta_steps: 0,
                            delta_pct: 0.0,
                        },
                    });
                    self.state = State::AxisOwned(OwnedAxis {
                        index: i,
                        last_value: value,
                        accumulator: 0.0,
                        last_bucket: Some(bucket),
                    });
                } else {
                    let stored = if axis.action == AxisAction::MediaSeek {
                        0.0
                    } else {
                        self.axis_values
                            .get(i)
                            .copied()
                            .unwrap_or(0.5)
                            .clamp(0.0, 1.0)
                    };
                    outs.push(Output::AxisOpened {
                        axis: i,
                        value: stored,
                        value_pct: stored * 100.0,
                        overlay: axis.overlay,
                    });
                    self.state = State::AxisOwned(OwnedAxis {
                        index: i,
                        last_value: value,
                        accumulator: 0.0,
                        last_bucket: None,
                    });
                }
                outs
            }
        }
    }

    fn begin_tracking(&mut self, now: u64, contacts: &[Contact]) -> Vec<Output> {
        let contacts = sorted_by_id(contacts.to_vec());
        let gates = self.make_gate_states(&contacts);
        let pending_match = self.match_control(&contacts);
        let mut pending = None;
        if let Some((kind, hold_ms)) = pending_match {
            if hold_ms == 0 {
                self.state = State::Tracking(Tracking {
                    total: contacts.len(),
                    start_ms: now,
                    start_contacts: contacts.clone(),
                    last_contacts: contacts.clone(),
                    last_ms: now,
                    rotation_ungated: 0.0,
                    gates: Vec::new(),
                    pending: None,
                });
                return self.open_control(kind, &contacts, now);
            }
            pending = Some(PendingControl {
                kind,
                deadline_ms: now + hold_ms,
            });
        }
        self.state = State::Tracking(Tracking {
            total: contacts.len(),
            start_ms: now,
            start_contacts: contacts.clone(),
            last_contacts: contacts,
            last_ms: now,
            rotation_ungated: 0.0,
            gates,
            pending,
        });
        Vec::new()
    }

    /// Expire pending control-hold timers at `now`. Called by the event loop and
    /// automatically at the start of `on_frame`.
    pub fn advance(&mut self, now: u64) -> Vec<Output> {
        let pending = match &self.state {
            State::Tracking(tr) => tr.pending,
            _ => None,
        };
        let Some(p) = pending else { return Vec::new() };
        if now < p.deadline_ms {
            return Vec::new();
        }
        let contacts = match &self.state {
            State::Tracking(tr) => tr.last_contacts.clone(),
            _ => return Vec::new(),
        };
        self.open_control(p.kind, &contacts, now)
    }

    fn update_owned_dock(
        &mut self,
        dock_idx: usize,
        selected_in: usize,
        contacts: &[Contact],
    ) -> Vec<Output> {
        let Some(sel) = Self::dock_selection(&self.config.docks[dock_idx], contacts) else {
            return Vec::new();
        };
        if sel != selected_in {
            self.state = State::DockOwned(OwnedDock {
                index: dock_idx,
                selected: sel,
            });
            vec![Output::DockSelectionChanged {
                dock: dock_idx,
                item: sel,
            }]
        } else {
            Vec::new()
        }
    }

    fn update_owned_axis(&mut self, mut owned: OwnedAxis, contacts: &[Contact]) -> Vec<Output> {
        let i = owned.index;
        let axis = self.config.axes[i].clone();
        let Some(value) = self.axis_effective_value(&axis, contacts) else {
            return Vec::new();
        };
        let mut outs = Vec::new();
        match axis.mode {
            AxisMode::Absolute => {
                let (bucket, q_value, q_pct) = Self::quantize_absolute(&axis, value);
                if owned.last_bucket != Some(bucket) {
                    let prev = owned.last_bucket.unwrap_or(0);
                    let delta_steps = bucket - prev;
                    let update = AxisUpdate {
                        value: q_value,
                        value_pct: q_pct,
                        steps: 1,
                        delta_steps,
                        delta_pct: delta_steps as f64 * axis.step_pct,
                    };
                    outs.push(Output::AxisChanged { axis: i, update });
                    owned.last_bucket = Some(bucket);
                }
                owned.last_value = value;
            }
            AxisMode::Relative => {
                let delta = value - owned.last_value;
                owned.last_value = value;
                owned.accumulator += delta;
                let step = axis.step_pct / 100.0;
                let k = ((owned.accumulator.abs() / step) + 1e-9).floor() as u64;
                if k > 0 {
                    let sign = if owned.accumulator > 0.0 { 1i64 } else { -1i64 };
                    owned.accumulator -= sign as f64 * k as f64 * step;
                    if owned.accumulator.abs() < 1e-12 {
                        owned.accumulator = 0.0;
                    }
                    let delta_steps = sign * k as i64;
                    if axis.action == AxisAction::MediaSeek {
                        let update = AxisUpdate {
                            value: 0.0,
                            value_pct: 0.0,
                            steps: k as u32,
                            delta_steps,
                            delta_pct: 0.0,
                        };
                        outs.push(Output::AxisChanged { axis: i, update });
                    } else {
                        let old = self.axis_values.get(i).copied().unwrap_or(0.5);
                        let stored = (old + sign as f64 * k as f64 * step).clamp(0.0, 1.0);
                        if (stored - old).abs() > 1e-12 {
                            self.axis_values[i] = stored;
                            let update = AxisUpdate {
                                value: stored,
                                value_pct: stored * 100.0,
                                steps: k as u32,
                                delta_steps,
                                delta_pct: delta_steps as f64 * axis.step_pct,
                            };
                            outs.push(Output::AxisChanged { axis: i, update });
                        }
                    }
                }
            }
        }
        self.state = State::AxisOwned(owned);
        outs
    }

    /// Earliest pending control-hold deadline, if any (for the event-loop poll timeout).
    pub fn next_deadline_ms(&self) -> Option<u64> {
        match &self.state {
            State::Tracking(tr) => tr.pending.map(|p| p.deadline_ms),
            _ => None,
        }
    }

    /// Feed one complete contact frame at monotonic time `now_ms`.
    pub fn on_frame(&mut self, now: u64, contacts: &[Contact]) -> Vec<Output> {
        let mut outs = self.advance(now);
        let normalized = sorted_by_id(contacts.to_vec());
        match std::mem::replace(&mut self.state, State::Idle) {
            State::Idle => {
                if !normalized.is_empty() {
                    outs.extend(self.begin_tracking(now, &normalized));
                }
            }
            State::Suppressed => {
                if normalized.is_empty() {
                    self.state = State::Idle;
                } else {
                    self.state = State::Suppressed;
                }
            }
            State::Tracking(mut tr) => {
                let c = normalized.len();
                if c > tr.total {
                    outs.extend(self.begin_tracking(now, &normalized));
                } else if c == tr.total {
                    Self::update_full_frame(
                        &mut tr,
                        &normalized,
                        self.pad_w,
                        self.pad_h,
                        &self.config.zones,
                        self.config.engine.gate_slop_mm,
                        self.config.engine.tap_slop_mm,
                    );
                    tr.last_ms = now;
                    self.state = State::Tracking(tr);
                } else {
                    // c < total: complete using the last full-count frame.
                    self.state = State::Tracking(tr);
                    outs.extend(self.complete_tracking(now));
                    self.state = if c > 0 {
                        State::Suppressed
                    } else {
                        State::Idle
                    };
                }
            }
            State::DockOwned(owned) => {
                if normalized.is_empty() {
                    outs.push(Output::DockCommitted {
                        dock: owned.index,
                        item: owned.selected,
                    });
                    outs.push(Output::DockClosed {
                        dock: owned.index,
                        committed: true,
                    });
                    self.state = State::Idle;
                } else {
                    self.state = State::DockOwned(owned.clone());
                    outs.extend(self.update_owned_dock(owned.index, owned.selected, &normalized));
                }
            }
            State::AxisOwned(owned) => {
                if normalized.is_empty() {
                    outs.push(Output::AxisClosed {
                        axis: owned.index,
                        committed: true,
                    });
                    self.state = State::Idle;
                } else {
                    let axis = &self.config.axes[owned.index];
                    let left = if axis.on_leave != AxisOnLeave::Continue {
                        centroid(&normalized).is_some_and(|c| !self.zone_contains(&axis.zone, c))
                    } else {
                        false
                    };
                    if left {
                        outs.push(Output::AxisLeft {
                            axis: owned.index,
                            undo: axis.on_leave == AxisOnLeave::Undo,
                        });
                        self.state = State::Suppressed;
                    } else {
                        outs.extend(self.update_owned_axis(owned, &normalized));
                    }
                }
            }
        }
        outs
    }

    /// Clear candidate/control/sequence state without commits or axis dispatches.
    /// If contacts were active, wait for a zero-contact frame before recognizing again.
    pub fn reset(&mut self) -> Vec<Output> {
        let old = std::mem::replace(&mut self.state, State::Idle);
        let mut outs = Vec::new();
        match old {
            State::Idle => self.state = State::Idle,
            State::Tracking(_) | State::Suppressed => self.state = State::Suppressed,
            State::DockOwned(owned) => {
                outs.push(Output::DockClosed {
                    dock: owned.index,
                    committed: false,
                });
                self.state = State::Suppressed;
            }
            State::AxisOwned(owned) => {
                outs.push(Output::AxisClosed {
                    axis: owned.index,
                    committed: false,
                });
                self.state = State::Suppressed;
            }
        }
        self.seq_progress.fill((0, 0));
        outs
    }
}

fn centroid_of_refs(contacts: &[&Contact]) -> Option<Point> {
    if contacts.is_empty() {
        return None;
    }
    let n = contacts.len() as f64;
    Some(Point::new(
        contacts.iter().map(|c| c.x).sum::<f64>() / n,
        contacts.iter().map(|c| c.y).sum::<f64>() / n,
    ))
}

fn spread_mm(contacts: &[Contact], w: f64, h: f64) -> f64 {
    let Some(c) = centroid(contacts) else {
        return 0.0;
    };
    contacts
        .iter()
        .map(|p| ((p.x - c.x) * w).hypot((p.y - c.y) * h))
        .sum::<f64>()
        / contacts.len() as f64
}

fn rotation_delta_with(
    prev: &[Contact],
    curr: &[Contact],
    exclude: &BTreeSet<i32>,
    w: f64,
    h: f64,
) -> f64 {
    let pa: Vec<&Contact> = prev.iter().filter(|c| !exclude.contains(&c.id)).collect();
    let ca: Vec<&Contact> = curr.iter().filter(|c| !exclude.contains(&c.id)).collect();
    if pa.len() < 2 || ca.len() < 2 {
        return 0.0;
    }
    let (Some(pc), Some(cc)) = (centroid_of_refs(&pa), centroid_of_refs(&ca)) else {
        return 0.0;
    };
    let mut map = BTreeMap::new();
    for c in &pa {
        map.insert(c.id, (c.x, c.y));
    }
    let mut sum = 0.0;
    let mut n = 0usize;
    for c in &ca {
        let Some((px, py)) = map.get(&c.id) else {
            continue;
        };
        let (pdx, pdy) = ((px - pc.x) * w, (py - pc.y) * h);
        let (cdx, cdy) = ((c.x - cc.x) * w, (c.y - cc.y) * h);
        if pdx.hypot(pdy) <= EPS || cdx.hypot(cdy) <= EPS {
            continue;
        }
        sum += angle_delta(pdy.atan2(pdx), cdy.atan2(cdx));
        n += 1;
    }
    if n == 0 { 0.0 } else { sum / n as f64 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    const ZONES: &str = "\
[zones]
top = { rect = [0, 0, 100, 12] }
bottom-left = { rect = [0, 75, 25, 25] }
left = { rect = [0, 0, 10, 100] }
right = { rect = [90, 0, 10, 100] }
bottom = { rect = [0, 88, 100, 12] }
";

    fn cfg(extra: &str) -> Config {
        Config::parse(&format!("{ZONES}\n{extra}")).unwrap()
    }
    fn engine(extra: &str) -> Engine {
        Engine::new(cfg(extra), 100.0, 100.0)
    }
    fn fr(items: &[(u16, i32, f64, f64)]) -> Vec<Contact> {
        items
            .iter()
            .map(|&(s, id, x, y)| Contact::new(s, id, x, y))
            .collect()
    }
    fn three(x: f64, y: f64) -> Vec<Contact> {
        fr(&[(0, 1, x - 0.1, y), (1, 2, x, y), (2, 3, x + 0.1, y)])
    }
    fn fired(outs: &[Output]) -> Vec<usize> {
        outs.iter()
            .filter_map(|o| match o {
                Output::BindingFired { binding, .. } => Some(*binding),
                Output::SequenceFired { sequence, .. } => Some(1000 + *sequence),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn card_swipe_binding_and_diagonal_enablement() {
        let mut e = engine("[[bindings]]\ngesture=\"3-finger-swipe-left\"\ncommand=\"left\"\n");
        assert!(e.on_frame(0, &three(0.7, 0.5)).is_empty());
        assert!(e.on_frame(100, &three(0.4, 0.5)).is_empty());
        let out = e.on_frame(110, &three(0.4, 0.5)[..2]);
        assert_eq!(fired(&out), vec![0]);
        assert!(e.on_frame(120, &[]).is_empty());
        // Wide diagonal movement still maps to the cardinal when no diagonal consumer exists.
        let _ = e.on_frame(200, &three(0.7, 0.6));
        let _ = e.on_frame(280, &three(0.4, 0.3));
        let out = e.on_frame(290, &[]);
        assert_eq!(fired(&out), vec![0]);

        let mut d = engine("[[bindings]]\ngesture=\"3-finger-swipe-up-right\"\ncommand=\"ur\"\n");
        let _ = d.on_frame(0, &three(0.4, 0.7));
        let _ = d.on_frame(100, &three(0.7, 0.4));
        assert_eq!(fired(&d.on_frame(110, &[])), vec![0]);
        // Without any diagonal consumer, an up-right swipe falls back to cardinal right.
        let mut r = engine("[[bindings]]\ngesture=\"3-finger-swipe-right\"\ncommand=\"r\"\n");
        let _ = r.on_frame(0, &three(0.4, 0.7));
        let _ = r.on_frame(100, &three(0.7, 0.4));
        assert_eq!(fired(&r.on_frame(110, &[])), vec![0]);
        // With a diagonal consumer, 8-sector mode is active: an unbound diagonal fires nothing.
        let mut q = engine(
            "[[bindings]]\ngesture=\"3-finger-swipe-right\"\ncommand=\"r\"\n[[bindings]]\ngesture=\"3-finger-swipe-up-right\"\ncommand=\"ur\"\n",
        );
        let _ = q.on_frame(0, &three(0.4, 0.4));
        let _ = q.on_frame(100, &three(0.7, 0.7));
        assert!(fired(&q.on_frame(110, &[])).is_empty());
    }

    #[test]
    fn binding_priority_exact_zone_order() {
        let e_cfg = "\
[[bindings]]
name=\"wild\"
gesture=\"swipe-left\"
command=\"w\"
[[bindings]]
name=\"exact-zoned\"
gesture=\"3-finger-swipe-left\"
zone=\"left\"
command=\"ez\"
[[bindings]]
name=\"exact-unzoned\"
gesture=\"3-finger-swipe-left\"
command=\"eu\"
";
        let mut e = engine(e_cfg);
        // centroid x=0.05 => inside left (0..0.10).
        let _ = e.on_frame(0, &three(0.05, 0.5));
        let _ = e.on_frame(80, &three(-0.25, 0.5));
        assert_eq!(fired(&e.on_frame(90, &[])), vec![1]);
        // centroid 0.5: exact-unzoned beats wildcard.
        let _ = e.on_frame(200, &three(0.5, 0.5));
        let _ = e.on_frame(280, &three(0.2, 0.5));
        assert_eq!(fired(&e.on_frame(290, &[])), vec![2]);
        // wildcard only applies when no exact binding matches.
        let mut w = engine(
            "[[bindings]]\ngesture=\"swipe-left\"\ncommand=\"w\"\n[[bindings]]\ngesture=\"4-finger-swipe-left\"\ncommand=\"four\"\n",
        );
        let _ = w.on_frame(0, &three(0.7, 0.5));
        let _ = w.on_frame(100, &three(0.4, 0.5));
        assert_eq!(fired(&w.on_frame(110, &[])), vec![0]);
    }

    #[test]
    fn staggered_landing_lift_suppression_and_added_finger() {
        let mut e = engine(
            "[[bindings]]\ngesture=\"3-finger-swipe-left\"\ncommand=\"three\"\n[[bindings]]\ngesture=\"swipe-left\"\ncommand=\"any\"\n",
        );
        let _ = e.on_frame(0, &three(0.7, 0.5)[..1]);
        let _ = e.on_frame(10, &three(0.7, 0.5)[..2]);
        let _ = e.on_frame(20, &three(0.7, 0.5));
        let _ = e.on_frame(120, &three(0.4, 0.5));
        // First lift completes the candidate; remaining contacts must not fire the wildcard.
        let out = e.on_frame(130, &three(0.4, 0.5)[..2]);
        assert_eq!(fired(&out), vec![0]);
        assert!(fired(&e.on_frame(140, &three(0.4, 0.5)[..1])).is_empty());
        assert!(e.on_frame(150, &[]).is_empty());
        // Moving with two fingers then adding a third restarts at the new count/centroid.
        let _ = e.on_frame(200, &three(0.7, 0.5)[..2]);
        let _ = e.on_frame(220, &three(0.4, 0.5)[..2]);
        let _ = e.on_frame(230, &three(0.7, 0.5)[..2]); // two fingers move back
        let _ = e.on_frame(240, &three(0.7, 0.5)); // third finger lands at x=0.7
        let _ = e.on_frame(320, &three(0.4, 0.5));
        assert_eq!(fired(&e.on_frame(330, &[])), vec![0]);
    }

    #[test]
    fn tap_hold_pinch_rotate_and_timeout() {
        let mut tap = engine("[[bindings]]\ngesture=\"4-finger-tap\"\ncommand=\"t\"\n");
        let four = fr(&[
            (0, 1, 0.4, 0.5),
            (1, 2, 0.5, 0.5),
            (2, 3, 0.6, 0.5),
            (3, 4, 0.7, 0.5),
        ]);
        let _ = tap.on_frame(0, &four);
        let _ = tap.on_frame(100, &four);
        let out = tap.on_frame(120, &[]);
        assert_eq!(fired(&out), vec![0]);
        let cfg_tap = &out[0];
        if let Output::BindingFired { context, .. } = cfg_tap {
            assert_eq!(context.gesture.to_string(), "4-finger-tap");
        }
        // Slow hold: 4-finger tap does not fire, hold binding does.
        let mut h = engine(
            "[[bindings]]\ngesture=\"4-finger-tap\"\ncommand=\"t\"\n[[bindings]]\ngesture=\"hold\"\ncommand=\"h\"\n[[bindings]]\ngesture=\"3-finger-hold+0.5\"\ncommand=\"h3\"\n[[bindings]]\ngesture=\"hold+1.0\"\ncommand=\"h1\"\n",
        );
        let _ = h.on_frame(0, &four);
        let _ = h.on_frame(1600, &four);
        let out = h.on_frame(1700, &[]);
        // Hold ignores timeout; 1.7s selects largest delay 1.0 (wildcard) over 0.5 exact.
        assert_eq!(fired(&out), vec![3]);
        if let Output::BindingFired { context, .. } = &out[0] {
            assert_eq!(context.gesture.to_string(), "4-finger-hold+1");
        }
        let _ = h.on_frame(2000, &three(0.5, 0.5));
        let _ = h.on_frame(2500, &three(0.5, 0.5));
        assert_eq!(fired(&h.on_frame(2510, &[])), vec![2]);

        // Pinch out (fingers move apart).
        let mut p = engine(
            "[[bindings]]\ngesture=\"pinch-out\"\ncommand=\"po\"\n[[bindings]]\ngesture=\"pinch-in\"\ncommand=\"pi\"\n",
        );
        let two = |gap: f64| fr(&[(0, 1, 0.5 - gap, 0.5), (1, 2, 0.5 + gap, 0.5)]);
        let _ = p.on_frame(0, &two(0.075));
        let _ = p.on_frame(100, &two(0.225));
        assert_eq!(fired(&p.on_frame(110, &[])), vec![0]);
        let _ = p.on_frame(200, &two(0.225));
        let _ = p.on_frame(300, &two(0.05));
        assert_eq!(fired(&p.on_frame(310, &[])), vec![1]);

        // Rotation (clockwise positive in screen coords) beats spread when enabled.
        let mut r = engine(
            "[[bindings]]\ngesture=\"pinch-clockwise\"\ncommand=\"cw\"\n[[bindings]]\ngesture=\"pinch-out\"\ncommand=\"po\"\n",
        );
        let (a0, b0) = ((0.3, 0.5), (0.7, 0.5));
        let ang = 45.0f64.to_radians();
        let (s, c) = (ang.sin(), ang.cos());
        let a1 = (0.5 - 0.2 * c, 0.5 - 0.2 * s);
        let b1 = (0.5 + 0.2 * c, 0.5 + 0.2 * s);
        let _ = r.on_frame(0, &fr(&[(0, 1, a0.0, a0.1), (1, 2, b0.0, b0.1)]));
        let _ = r.on_frame(100, &fr(&[(0, 1, a1.0, a1.1), (1, 2, b1.0, b1.1)]));
        assert_eq!(fired(&r.on_frame(110, &[])), vec![0]);
        // Without rotation consumers, rotation is ignored and equal spread yields nothing.
        let mut no_rot = engine("[[bindings]]\ngesture=\"pinch-out\"\ncommand=\"po\"\n");
        let _ = no_rot.on_frame(0, &fr(&[(0, 1, a0.0, a0.1), (1, 2, b0.0, b0.1)]));
        let _ = no_rot.on_frame(100, &fr(&[(0, 1, a1.0, a1.1), (1, 2, b1.0, b1.1)]));
        assert!(fired(&no_rot.on_frame(110, &[])).is_empty());

        // Timeout rejects slow non-hold gestures.
        let mut t = engine("[[bindings]]\ngesture=\"3-finger-swipe-left\"\ncommand=\"x\"\n");
        let _ = t.on_frame(0, &three(0.7, 0.5));
        let _ = t.on_frame(1600, &three(0.4, 0.5));
        assert!(fired(&t.on_frame(1610, &[])).is_empty());
    }

    #[test]
    fn gate_anchor_wins_then_drift_and_absence_fall_back() {
        let e_cfg = "\
[[bindings]]
name=\"focus-left\"
gesture=\"3-finger-swipe-left\"
command=\"focus\"
[[bindings]]
name=\"anchored\"
gesture=\"2-finger-swipe-left\"
gate_zone=\"bottom-left\"
gate_fingers=1
command=\"anchored\"
";
        let mut e = engine(e_cfg);
        let start = fr(&[(0, 1, 0.1, 0.9), (1, 2, 0.5, 0.5), (2, 3, 0.6, 0.5)]);
        let moved = fr(&[(0, 1, 0.1, 0.9), (1, 2, 0.2, 0.5), (2, 3, 0.3, 0.5)]);
        let _ = e.on_frame(0, &start);
        let _ = e.on_frame(100, &moved);
        let out = e.on_frame(110, &moved[..2]);
        assert_eq!(fired(&out), vec![1]);
        if let Output::BindingFired { context, .. } = &out[0] {
            assert_eq!(context.fingers, 2);
            assert_eq!(context.gesture.to_string(), "2-finger-swipe-left");
        }
        assert!(e.on_frame(120, &[]).is_empty());

        // Anchor drifts > gate_slop_mm (10mm in our 100x100 pad): gated interpretation cancels,
        // ungated 3-finger swipe-left fires default binding.
        let start_drift = fr(&[(0, 1, 0.1, 0.76), (1, 2, 0.5, 0.5), (2, 3, 0.6, 0.5)]);
        let _ = e.on_frame(200, &start_drift);
        let drift_mid = fr(&[(0, 1, 0.1, 0.92), (1, 2, 0.35, 0.5), (2, 3, 0.45, 0.5)]);
        let drifted = fr(&[(0, 1, 0.1, 0.92), (1, 2, 0.10, 0.5), (2, 3, 0.20, 0.5)]);
        let _ = e.on_frame(250, &drift_mid);
        let _ = e.on_frame(300, &drifted);
        assert_eq!(fired(&e.on_frame(310, &[])), vec![0]);

        // No contact starts in the gate zone -> only ungated interpretation.
        let _ = e.on_frame(400, &three(0.7, 0.5));
        let _ = e.on_frame(480, &three(0.4, 0.5));
        assert_eq!(fired(&e.on_frame(490, &[])), vec![0]);
    }

    #[test]
    fn sequence_completion_suppresses_final_binding_and_expires() {
        let seq = "\
[[sequences]]
name=\"up-left\"
window_ms=900
command=\"combo\"
steps=[{gesture=\"4-finger-swipe-up\"},{gesture=\"3-finger-swipe-left\"}]
[[bindings]]
gesture=\"3-finger-swipe-left\"
command=\"focus-left\"
";
        let four_y = |y: f64| {
            fr(&[
                (0, 1, 0.4, y),
                (1, 2, 0.5, y),
                (2, 3, 0.6, y),
                (3, 4, 0.7, y),
            ])
        };
        let mut e = engine(seq);
        // Leader 4-finger swipe up at y .7 -> .6 (10mm only? need 25mm): .8 -> .5 (30mm), outside top dock zone.
        let _ = e.on_frame(0, &four_y(0.8));
        let _ = e.on_frame(100, &four_y(0.5));
        assert!(e.on_frame(200, &[]).is_empty());
        let _ = e.on_frame(300, &three(0.7, 0.5));
        let _ = e.on_frame(400, &three(0.4, 0.5));
        assert_eq!(fired(&e.on_frame(1100, &[])), vec![1000]);
        // Exactly window boundary is valid; after window, standalone focus-left fires.
        let _ = e.on_frame(2000, &four_y(0.8));
        let _ = e.on_frame(2100, &four_y(0.5));
        let _ = e.on_frame(2200, &[]);
        let _ = e.on_frame(3000, &three(0.7, 0.5));
        let _ = e.on_frame(3100, &three(0.4, 0.5));
        assert_eq!(fired(&e.on_frame(3101, &[])), vec![0]);
        // Mismatched follower resets sequence and fires its own binding.
        let _ = e.on_frame(4000, &four_y(0.8));
        let _ = e.on_frame(4100, &four_y(0.5));
        let _ = e.on_frame(4200, &[]);
        let _ = e.on_frame(4300, &three(0.4, 0.5));
        let _ = e.on_frame(4400, &three(0.7, 0.5)); // right, not left
        assert!(fired(&e.on_frame(4410, &[])).is_empty());
    }

    #[test]
    fn dock_selection_pending_timer_and_cancel() {
        let e_cfg = "\
[[docks]]
name=\"q\"
zone=\"top\"
fingers=3
hold_ms=0
items=[{label=\"A\",command=\"a\"},{label=\"B\",command=\"b\"},{label=\"C\",command=\"c\"}]
";
        let mut e = engine(e_cfg);
        let top = |x: f64| {
            fr(&[
                (0, 1, x - 0.1, 0.05),
                (1, 2, x, 0.05),
                (2, 3, x + 0.1, 0.05),
            ])
        };
        let out = e.on_frame(0, &top(0.1));
        assert_eq!(out, vec![Output::DockOpened { dock: 0, item: 0 }]);
        assert_eq!(
            e.on_frame(50, &top(0.6)),
            vec![Output::DockSelectionChanged { dock: 0, item: 1 }]
        );
        assert_eq!(
            e.on_frame(100, &top(0.9)),
            vec![Output::DockSelectionChanged { dock: 0, item: 2 }]
        );
        let out = e.on_frame(150, &[]);
        assert_eq!(
            out,
            vec![
                Output::DockCommitted { dock: 0, item: 2 },
                Output::DockClosed {
                    dock: 0,
                    committed: true
                }
            ]
        );

        // Pending hold: movement before deadline cancels; still fingers open via advance.
        let pending_cfg = "[[docks]]\nname=\"p\"\nzone=\"top\"\nfingers=2\nhold_ms=200\nitems=[{label=\"A\",command=\"a\"},{label=\"B\",command=\"b\"}]\n";
        let mut p = engine(pending_cfg);
        let two = |x: f64| fr(&[(0, 1, x - 0.05, 0.05), (1, 2, x + 0.05, 0.05)]);
        assert!(p.on_frame(0, &two(0.3)).is_empty());
        // Lift before deadline: no dock.
        assert!(p.on_frame(150, &[]).is_empty());
        assert!(p.on_frame(200, &two(0.7)).is_empty());
        // Frame at deadline opens through advance before selection update; then lift commits.
        let out = p.on_frame(400, &two(0.7));
        assert_eq!(out, vec![Output::DockOpened { dock: 0, item: 1 }]);
        let out = p.on_frame(410, &[]);
        assert_eq!(
            out,
            vec![
                Output::DockCommitted { dock: 0, item: 1 },
                Output::DockClosed {
                    dock: 0,
                    committed: true
                }
            ]
        );

        // Pending drift cancels; normal gesture resolution then fires the swipe binding.
        let drift_cfg = "[[docks]]\nname=\"p\"\nzone=\"top\"\nfingers=2\nhold_ms=200\nitems=[{label=\"A\",command=\"a\"}]\n[[bindings]]\ngesture=\"2-finger-swipe-right\"\ncommand=\"swipe\"\n";
        let mut d = engine(drift_cfg);
        let _ = d.on_frame(0, &two(0.3));
        let moved = fr(&[(0, 1, 0.4, 0.05), (1, 2, 0.5, 0.05)]);
        let further = fr(&[(0, 1, 0.65, 0.05), (1, 2, 0.75, 0.05)]);
        let _ = d.on_frame(100, &moved);
        let _ = d.on_frame(150, &further);
        let out = d.on_frame(160, &[]);
        assert_eq!(fired(&out), vec![0]);
    }

    #[test]
    fn absolute_and_relative_axes_emit_expected_updates() {
        let abs_cfg = "\
[[axes]]
name=\"seek\"
zone=\"bottom\"
axis=\"x\"
fingers=1
mode=\"absolute\"
step_pct=10.0
label=\"Seek\"
overlay=true
command=\"seek {value_pct}\"
";
        let mut a = engine(abs_cfg);
        let out = a.on_frame(0, &fr(&[(0, 1, 0.50, 0.9)]));
        assert_eq!(
            out[0],
            Output::AxisOpened {
                axis: 0,
                value: 0.5,
                value_pct: 50.0,
                overlay: true
            }
        );
        assert_eq!(
            out[1],
            Output::AxisChanged {
                axis: 0,
                update: AxisUpdate {
                    value: 0.5,
                    value_pct: 50.0,
                    steps: 1,
                    delta_steps: 0,
                    delta_pct: 0.0
                }
            }
        );
        // Same bucket => nothing; next bucket => signed delta.
        assert!(a.on_frame(50, &fr(&[(0, 1, 0.54, 0.9)])).is_empty());
        let out = a.on_frame(100, &fr(&[(0, 1, 0.56, 0.9)]));
        let upd = out
            .iter()
            .find_map(|o| {
                if let Output::AxisChanged { update, .. } = o {
                    Some(*update)
                } else {
                    None
                }
            })
            .unwrap();
        assert_eq!(
            (upd.steps, upd.delta_steps, upd.delta_pct, upd.value_pct),
            (1, 1, 10.0, 60.0)
        );
        let out = a.on_frame(150, &fr(&[(0, 1, 0.44, 0.9)]));
        let upd = out
            .iter()
            .find_map(|o| {
                if let Output::AxisChanged { update, .. } = o {
                    Some(*update)
                } else {
                    None
                }
            })
            .unwrap();
        assert_eq!(
            (upd.delta_steps, upd.delta_pct, upd.value_pct),
            (-2, -20.0, 40.0)
        );
        assert_eq!(
            a.on_frame(200, &[]),
            vec![Output::AxisClosed {
                axis: 0,
                committed: true,
            }]
        );

        let rel_cfg = "\
[[axes]]
name=\"scroll\"
zone=\"bottom\"
axis=\"x\"
fingers=1
mode=\"relative\"
step_pct=5.0
overlay=false
command=\"scroll {steps} {delta_steps} {delta_pct}\"
";
        let mut r = engine(rel_cfg);
        let out = r.on_frame(0, &fr(&[(0, 1, 0.10, 0.9)]));
        assert_eq!(
            out,
            vec![Output::AxisOpened {
                axis: 0,
                value: 0.5,
                value_pct: 50.0,
                overlay: false
            }]
        );
        // +12% => 2 whole steps (+10%), residual 2%.
        let out = r.on_frame(100, &fr(&[(0, 1, 0.22, 0.9)]));
        let ups: Vec<AxisUpdate> = out
            .iter()
            .filter_map(|o| {
                if let Output::AxisChanged { update, .. } = o {
                    Some(*update)
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(ups.len(), 1);
        assert_eq!(
            (ups[0].steps, ups[0].delta_steps, ups[0].delta_pct),
            (2, 2, 10.0)
        );
        assert!((ups[0].value_pct - 60.0).abs() < 1e-9);
        // -9% => accumulator -7% => 1 negative step, residual -2%.
        let out = r.on_frame(200, &fr(&[(0, 1, 0.13, 0.9)]));
        let ups: Vec<AxisUpdate> = out
            .iter()
            .filter_map(|o| {
                if let Output::AxisChanged { update, .. } = o {
                    Some(*update)
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(ups.len(), 1);
        assert_eq!(
            (ups[0].steps, ups[0].delta_steps, ups[0].delta_pct),
            (1, -1, -5.0)
        );
        assert!((ups[0].value_pct - 55.0).abs() < 1e-9);
        // Residual dropped on close; no update on the lift frame.
        assert_eq!(
            r.on_frame(300, &[]),
            vec![Output::AxisClosed {
                axis: 0,
                committed: true,
            }]
        );
        // Stored value persists into the next gesture.
        let out = r.on_frame(400, &fr(&[(0, 1, 0.90, 0.9)]));
        assert_eq!(out.len(), 1);
        match &out[0] {
            Output::AxisOpened {
                axis,
                value,
                value_pct,
                overlay,
            } => {
                assert_eq!(*axis, 0);
                assert!((value - 0.55).abs() < 1e-9);
                assert!((value_pct - 55.0).abs() < 1e-9);
                assert!(!overlay);
            }
            other => panic!("unexpected output {other:?}"),
        }
        let out = r.on_frame(500, &fr(&[(0, 1, 0.98, 0.9)]));
        let ups: Vec<AxisUpdate> = out
            .iter()
            .filter_map(|o| {
                if let Output::AxisChanged { update, .. } = o {
                    Some(*update)
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(ups.len(), 1);
        assert_eq!(ups[0].delta_steps, 1);
        assert!((ups[0].value_pct - 60.0).abs() < 1e-9);
    }

    #[test]
    fn media_axes_use_absolute_and_relative_gesture_semantics() {
        let abs_cfg = "\
[[axes]]
name=\"seek\"
zone=\"bottom\"
axis=\"x\"
fingers=1
mode=\"absolute\"
step_pct=10.0
action=\"media_seek\"
overlay=true
";
        let mut a = engine(abs_cfg);
        let out = a.on_frame(0, &fr(&[(0, 1, 0.50, 0.9)]));
        assert_eq!(
            out[0],
            Output::AxisOpened {
                axis: 0,
                value: 0.5,
                value_pct: 50.0,
                overlay: true
            }
        );
        assert!(matches!(out[1], Output::AxisChanged { .. }));
        let out = a.on_frame(100, &fr(&[(0, 1, 0.60, 0.9)]));
        assert!(matches!(out.as_slice(), [Output::AxisChanged { .. }]));
        assert_eq!(
            a.on_frame(200, &[]),
            vec![Output::AxisClosed {
                axis: 0,
                committed: true
            }]
        );

        let rel_cfg = "\
[[axes]]
name=\"seek-rel\"
zone=\"bottom\"
axis=\"x\"
fingers=2
mode=\"relative\"
step_pct=5.0
seek_step_ms=2000
action=\"media_seek\"
overlay=true
";
        let mut r = engine(rel_cfg);
        let out = r.on_frame(0, &fr(&[(0, 1, 0.10, 0.9), (1, 2, 0.10, 0.9)]));
        assert_eq!(
            out,
            vec![Output::AxisOpened {
                axis: 0,
                value: 0.0,
                value_pct: 0.0,
                overlay: true
            }]
        );
        // +12% => 2 whole steps; relative media emits deltas, not a stored level.
        let out = r.on_frame(100, &fr(&[(0, 1, 0.22, 0.9), (1, 2, 0.22, 0.9)]));
        let upd = out
            .iter()
            .find_map(|o| match o {
                Output::AxisChanged { update, .. } => Some(*update),
                _ => None,
            })
            .unwrap();
        assert_eq!((upd.steps, upd.delta_steps), (2, 2));
        assert_eq!(upd.value_pct, 0.0);
        assert_eq!(r.axis_values[0], 0.5, "media axis never edits stored level");
        // Residual +2% then -7% => -1 step (no persistent stored clamp).
        let out = r.on_frame(200, &fr(&[(0, 1, 0.13, 0.9), (1, 2, 0.13, 0.9)]));
        let upd = out
            .iter()
            .find_map(|o| match o {
                Output::AxisChanged { update, .. } => Some(*update),
                _ => None,
            })
            .unwrap();
        assert_eq!((upd.steps, upd.delta_steps), (1, -1));
        assert_eq!(r.axis_values[0], 0.5);
    }

    #[test]
    fn axis_leave_continue_cancel_and_undo() {
        let zone_cfg = |on_leave: &str| {
            format!(
                "[[axes]]\nname=\"seek\"\nzone=\"bottom\"\naxis=\"x\"\nfingers=1\nmode=\"absolute\"\nstep_pct=10.0\naction=\"media_seek\"\non_leave=\"{on_leave}\"\noverlay=true\n"
            )
        };
        // continue keeps updating outside the zone.
        let mut c = engine(&zone_cfg("continue"));
        let _ = c.on_frame(0, &fr(&[(0, 1, 0.50, 0.9)]));
        let out = c.on_frame(50, &fr(&[(0, 1, 0.20, 0.5)]));
        assert!(!out.iter().any(|o| matches!(o, Output::AxisLeft { .. })));
        assert_eq!(
            c.on_frame(100, &[]),
            vec![Output::AxisClosed {
                axis: 0,
                committed: true
            }]
        );

        // cancel leaves without committed close and suppresses until all-up.
        let mut x = engine(&zone_cfg("cancel"));
        let _ = x.on_frame(0, &fr(&[(0, 1, 0.50, 0.9)]));
        assert_eq!(
            x.on_frame(50, &fr(&[(0, 1, 0.20, 0.5)])),
            vec![Output::AxisLeft {
                axis: 0,
                undo: false
            }]
        );
        assert!(x.on_frame(60, &fr(&[(0, 1, 0.50, 0.9)])).is_empty());
        assert!(x.on_frame(70, &[]).is_empty());
        assert!(x.is_idle());

        // undo leaves with undo flag and also requires all contacts up.
        let mut u = engine(&zone_cfg("undo"));
        let _ = u.on_frame(0, &fr(&[(0, 1, 0.50, 0.9)]));
        assert_eq!(
            u.on_frame(50, &fr(&[(0, 1, 0.20, 0.5)])),
            vec![Output::AxisLeft {
                axis: 0,
                undo: true
            }]
        );
        assert!(u.on_frame(60, &fr(&[(0, 1, 0.50, 0.9)])).is_empty());

        // Reset is an uncommitted close (no undo).
        let mut z = engine(&zone_cfg("undo"));
        let _ = z.on_frame(0, &fr(&[(0, 1, 0.50, 0.9)]));
        assert_eq!(
            z.reset(),
            vec![Output::AxisClosed {
                axis: 0,
                committed: false
            }]
        );
    }

    #[test]
    fn pointer_lock_wanted_for_axes_gestures_and_pending_controls() {
        // No configured gesture/axis: no lock.
        let mut idle = engine("");
        assert!(!idle.wants_pointer_lock());
        let _ = idle.on_frame(0, &fr(&[(0, 1, 0.5, 0.9)]));
        assert!(!idle.wants_pointer_lock());

        // Tap-only config never locks.
        let mut tap = engine("[[bindings]]\ngesture=\"2-finger-tap\"\ncommand=\"x\"\n");
        let _ = tap.on_frame(0, &fr(&[(0, 1, 0.4, 0.5), (1, 2, 0.6, 0.5)]));
        assert!(!tap.wants_pointer_lock());

        // 3-finger swipe locks only while 3 contacts are tracking (not 1/2).
        let swipe_cfg = "[[bindings]]\ngesture=\"3-finger-swipe-left\"\ncommand=\"x\"\n";
        let mut swipe = engine(swipe_cfg);
        let _ = swipe.on_frame(0, &fr(&[(0, 1, 0.7, 0.5)]));
        assert!(!swipe.wants_pointer_lock());
        let _ = swipe.on_frame(10, &fr(&[(0, 1, 0.7, 0.5), (1, 2, 0.6, 0.5)]));
        assert!(!swipe.wants_pointer_lock());
        let _ = swipe.on_frame(
            20,
            &fr(&[(0, 1, 0.7, 0.5), (1, 2, 0.6, 0.5), (2, 3, 0.5, 0.5)]),
        );
        assert!(swipe.wants_pointer_lock());
        // Lifting one finger completes/suppresses; no longer active.
        let _ = swipe.on_frame(30, &fr(&[(0, 1, 0.4, 0.5), (1, 2, 0.3, 0.5)]));
        assert!(!swipe.wants_pointer_lock());

        // Zone-constrained gesture only locks when the start centroid matches its zone.
        let zoned = "[[bindings]]\ngesture=\"2-finger-swipe-up\"\nzone=\"top\"\ncommand=\"x\"\n";
        let mut z = engine(zoned);
        let outside = fr(&[(0, 1, 0.4, 0.6), (1, 2, 0.6, 0.6)]);
        let _ = z.on_frame(0, &outside);
        assert!(!z.wants_pointer_lock());
        let _ = z.on_frame(100, &[]);
        let inside = fr(&[(0, 1, 0.4, 0.05), (1, 2, 0.6, 0.05)]);
        let _ = z.on_frame(200, &inside);
        assert!(z.wants_pointer_lock());

        // Gate-anchored gesture needs exactly one start contact in the gate zone.
        let gated = "[[bindings]]\ngesture=\"2-finger-swipe-left\"\ngate_zone=\"left\"\ngate_fingers=1\ncommand=\"x\"\n";
        let mut g = engine(gated);
        let no_gate = fr(&[(0, 1, 0.5, 0.5), (1, 2, 0.6, 0.5), (2, 3, 0.7, 0.5)]);
        let _ = g.on_frame(0, &no_gate);
        assert!(!g.wants_pointer_lock());
        let _ = g.on_frame(100, &[]);
        let with_gate = fr(&[(0, 1, 0.05, 0.5), (1, 2, 0.5, 0.5), (2, 3, 0.6, 0.5)]);
        let _ = g.on_frame(200, &with_gate);
        assert!(g.wants_pointer_lock());

        // Pending and opened axes lock; leave/cancel/reset release.
        let axis_cfg = "[[axes]]\nname=\"v\"\nzone=\"bottom-left\"\naxis=\"x\"\nfingers=1\nhold_ms=200\nmode=\"absolute\"\ncommand=\"x\"\n";
        let mut a = engine(axis_cfg);
        let _ = a.on_frame(0, &fr(&[(0, 1, 0.1, 0.9)]));
        assert!(a.wants_pointer_lock(), "pending control");
        let _ = a.advance(200);
        assert!(a.wants_pointer_lock(), "opened control");
        let _ = a.on_frame(250, &[]);
        assert!(!a.wants_pointer_lock());

        // An opened dock also locks.
        let dock_cfg =
            "[[docks]]\nname=\"d\"\nzone=\"top\"\nfingers=3\nitems=[{label=\"A\",command=\"x\"}]\n";
        let mut d = engine(dock_cfg);
        let _ = d.on_frame(0, &three(0.5, 0.05));
        assert!(d.wants_pointer_lock());
        let _ = d.on_frame(50, &[]);
        assert!(!d.wants_pointer_lock());
    }

    #[test]
    fn reset_cancels_without_commit_and_requires_all_up() {
        let dock_cfg = "[[docks]]\nname=\"q\"\nzone=\"top\"\nfingers=3\nitems=[{label=\"A\",command=\"a\"}]\n[[bindings]]\ngesture=\"3-finger-swipe-left\"\ncommand=\"x\"\n";
        let mut e = engine(dock_cfg);
        let top = fr(&[(0, 1, 0.3, 0.05), (1, 2, 0.4, 0.05), (2, 3, 0.5, 0.05)]);
        assert!(matches!(
            e.on_frame(0, &top).as_slice(),
            [Output::DockOpened { .. }]
        ));
        assert_eq!(
            e.reset(),
            vec![Output::DockClosed {
                dock: 0,
                committed: false
            }]
        );
        // Fingers still down are ignored until a zero-contact frame.
        assert!(e.on_frame(100, &top).is_empty());
        assert!(e.on_frame(150, &[]).is_empty());
        assert!(e.is_idle());
        // Fresh gesture works afterwards.
        let _ = e.on_frame(200, &three(0.7, 0.5));
        let _ = e.on_frame(300, &three(0.4, 0.5));
        assert_eq!(fired(&e.on_frame(310, &[])), vec![0]);
    }
}
