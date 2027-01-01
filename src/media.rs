//! Native MPRIS2 media seeking (PLAN §3, §6.5.3, §7.3).
//!
//! The zbus worker runs on its own thread and never blocks the main poll loop. All
//! player selection, position anchoring, and seek coalescing logic is pure and
//! timestamp-driven in [`MediaController`] so it can be tested without D-Bus.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::num::NonZeroUsize;
use std::os::fd::RawFd;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use async_channel::{Receiver, Sender};
use futures_util::{FutureExt, StreamExt};
use zbus::{ObjectPath, OwnedObjectPath, OwnedVariant};

use crate::config::AxisMode;
use crate::engine::AxisUpdate;

pub const MEDIA_PREFIX: &str = "org.mpris.MediaPlayer2.";
const MPRIS_PATH: &str = "/org/mpris/MediaPlayer2";
const PLAYER_IFACE: &str = "org.mpris.MediaPlayer2.Player";
const PROPS_IFACE: &str = "org.freedesktop.DBus.Properties";
pub const SEEK_THROTTLE_MS: u64 = 80;

/// Writer-side duplicate is owned by the worker thread; owned by `MediaService`.
fn wake_eventfd(fd: RawFd) {
    let one: u64 = 1;
    unsafe {
        libc::write(fd, &one as *const u64 as *const libc::c_void, 8);
    }
}

fn drain_eventfd(fd: RawFd) {
    let mut buf = 0u64;
    unsafe {
        libc::read(fd, &mut buf as *mut u64 as *mut libc::c_void, 8);
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlayerSnapshot {
    pub bus_name: String,
    pub owner: String,
    pub track_id: String,
    pub title: String,
    pub url: String,
    pub duration_us: i64,
    pub position_us: i64,
    pub playing: bool,
    pub rate: f64,
}

impl PlayerSnapshot {
    fn track_identity_matches(&self, other: &Self) -> bool {
        self.bus_name == other.bus_name
            && self.owner == other.owner
            && self.track_id == other.track_id
            && self.title == other.title
            && self.url == other.url
            && self.duration_us == other.duration_us
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum MediaEvent {
    Player(Option<PlayerSnapshot>),
    SeekDone { command_id: u64, ok: bool },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeekCommand {
    pub command_id: u64,
    pub bus_name: String,
    pub track_id: String,
    pub target_us: i64,
    pub fallback_offset_us: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaPopupData {
    pub title: String,
    pub preview_us: i64,
    pub duration_us: i64,
}

enum WorkerCommand {
    Seek(SeekCommand),
    Shutdown,
}

/// Controls the dedicated zbus worker thread and its eventfd bridge.
pub struct MediaService {
    tx: Sender<WorkerCommand>,
    events: Arc<Mutex<VecDeque<MediaEvent>>>,
    read_fd: RawFd,
    join: Option<JoinHandle<()>>,
}

impl MediaService {
    pub fn start(player: String) -> Result<Self, String> {
        let (tx, rx) = async_channel::bounded(64);
        let events = Arc::new(Mutex::new(VecDeque::new()));
        let fd = unsafe { libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC) };
        if fd < 0 {
            return Err(format!(
                "cannot create media eventfd: {}",
                std::io::Error::last_os_error()
            ));
        }
        let write_fd = unsafe { libc::dup(fd) };
        if write_fd < 0 {
            unsafe { libc::close(fd) };
            return Err(format!(
                "cannot duplicate media eventfd: {}",
                std::io::Error::last_os_error()
            ));
        }
        let worker_events = Arc::clone(&events);
        let join = std::thread::Builder::new()
            .name("tpt-media".into())
            .spawn(move || {
                let result = zbus::block_on(worker_entry(
                    player,
                    rx,
                    Arc::clone(&worker_events),
                    write_fd,
                ));
                if let Err(e) = result {
                    eprintln!("touchpad-toolkit: media backend unavailable: {e}");
                    if let Ok(mut q) = worker_events.lock() {
                        q.push_back(MediaEvent::Player(None));
                    }
                    wake_eventfd(write_fd);
                }
                unsafe { libc::close(write_fd) };
            })
            .map_err(|e| {
                unsafe {
                    libc::close(write_fd);
                    libc::close(fd);
                }
                format!("cannot start media worker: {e}")
            })?;
        Ok(Self {
            tx,
            events,
            read_fd: fd,
            join: Some(join),
        })
    }

    pub fn event_fd(&self) -> RawFd {
        self.read_fd
    }

    /// Drain the eventfd and return all queued worker events.
    pub fn poll_events(&self) -> Vec<MediaEvent> {
        drain_eventfd(self.read_fd);
        let mut q = self.events.lock().unwrap();
        q.drain(..).collect()
    }

    pub fn send_seek(&self, command: SeekCommand) -> bool {
        if self.tx.try_send(WorkerCommand::Seek(command)).is_ok() {
            true
        } else {
            eprintln!("touchpad-toolkit: media seek queue full; dropping seek");
            false
        }
    }

    pub fn shutdown(&mut self) {
        if self.tx.try_send(WorkerCommand::Shutdown).is_err() {
            let _ = self.tx.send_blocking(WorkerCommand::Shutdown);
        }
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
        if self.read_fd >= 0 {
            unsafe { libc::close(self.read_fd) };
            self.read_fd = -1;
        }
    }
}

impl Drop for MediaService {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[derive(Debug, Clone)]
struct CachedPlayer {
    snapshot: PlayerSnapshot,
    sampled_at_ms: u64,
}

impl CachedPlayer {
    fn position_at(&self, now_ms: u64) -> i64 {
        let base = self
            .snapshot
            .position_us
            .clamp(0, self.snapshot.duration_us);
        if !self.snapshot.playing {
            return base;
        }
        let elapsed_ms = now_ms.saturating_sub(self.sampled_at_ms) as f64;
        let rate = if self.snapshot.rate.is_finite() && self.snapshot.rate > 0.0 {
            self.snapshot.rate
        } else {
            1.0
        };
        (base + (elapsed_ms * rate * 1000.0).round() as i64).clamp(0, self.snapshot.duration_us)
    }
}

#[derive(Debug, Clone)]
struct Scrub {
    id: u64,
    overlay: bool,
    mode: AxisMode,
    seek_step_ms: u64,
    label: String,
    snapshot: PlayerSnapshot,
    base_position_us: i64,
    duration_us: i64,
    cumulative_steps: i64,
    target_us: i64,
    last_sent_target: Option<i64>,
    finished: bool,
    restoring: bool,
}

#[derive(Debug, Clone)]
struct PendingSeek {
    scrub_id: u64,
    target_us: i64,
    final_: bool,
}

#[derive(Debug, Clone)]
struct InFlight {
    command_id: u64,
    scrub_id: u64,
    target_us: i64,
}

/// Pure (no-D-Bus, timestamp-driven) media coordinator used by the session.
#[derive(Debug, Default)]
pub struct MediaController {
    player: Option<CachedPlayer>,
    scrub: Option<Scrub>,
    pending: Option<PendingSeek>,
    in_flight: Option<InFlight>,
    last_send_ms: Option<u64>,
    next_scrub_id: u64,
    next_command_id: u64,
}

impl MediaController {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn has_player(&self) -> bool {
        self.player.is_some()
    }

    pub fn scrub_active(&self) -> bool {
        self.scrub.is_some()
    }

    pub fn player_snapshot(&self) -> Option<&PlayerSnapshot> {
        self.player.as_ref().map(|p| &p.snapshot)
    }

    pub fn popup(&self) -> Option<MediaPopupData> {
        let s = self.scrub.as_ref()?;
        if !s.overlay || s.finished {
            return None;
        }
        Some(MediaPopupData {
            title: if s.snapshot.title.is_empty() {
                s.label.clone()
            } else {
                s.snapshot.title.clone()
            },
            preview_us: s.target_us.clamp(0, s.duration_us),
            duration_us: s.duration_us,
        })
    }

    pub fn next_deadline_ms(&self) -> Option<u64> {
        if self.in_flight.is_some() {
            return None;
        }
        let pending = self.pending.as_ref()?;
        if pending.final_ {
            return None;
        }
        self.last_send_ms.map(|t| t + SEEK_THROTTLE_MS)
    }

    pub fn on_player(&mut self, snapshot: Option<PlayerSnapshot>, now_ms: u64) {
        let Some(snap) = snapshot else {
            self.player = None;
            self.cancel_scrub();
            return;
        };
        if snap.duration_us <= 0 {
            self.player = None;
            self.cancel_scrub();
            return;
        }
        if let Some(scrub) = &self.scrub
            && !scrub.snapshot.track_identity_matches(&snap)
        {
            self.cancel_scrub();
        }
        self.player = Some(CachedPlayer {
            snapshot: snap,
            sampled_at_ms: now_ms,
        });
    }

    fn current_position(&self, now_ms: u64) -> Option<i64> {
        self.player.as_ref().map(|p| p.position_at(now_ms))
    }

    /// Open a media scrub for an engine axis. Returns true when a player snapshot is
    /// available and the scrub is active.
    pub fn open(
        &mut self,
        _axis: usize,
        overlay: bool,
        mode: AxisMode,
        seek_step_ms: u64,
        label: &str,
        now_ms: u64,
    ) -> bool {
        // A second control takes over the single media scrub and popup slot.
        self.cancel_scrub();
        let Some(player) = &self.player else {
            return false;
        };
        let snapshot = player.snapshot.clone();
        let base = player.position_at(now_ms);
        self.next_scrub_id += 1;
        let id = self.next_scrub_id;
        self.scrub = Some(Scrub {
            id,
            overlay,
            mode,
            seek_step_ms,
            label: label.to_string(),
            duration_us: snapshot.duration_us,
            snapshot,
            base_position_us: base,
            cumulative_steps: 0,
            target_us: base,
            last_sent_target: None,
            finished: false,
            restoring: false,
        });
        true
    }

    pub fn update_absolute(&mut self, value_pct: f64, now_ms: u64) {
        let _ = now_ms;
        let Some(scrub) = &mut self.scrub else {
            return;
        };
        if scrub.finished || scrub.mode != AxisMode::Absolute {
            return;
        }
        let frac = (value_pct / 100.0).clamp(0.0, 1.0);
        let target = (frac * scrub.duration_us as f64).round() as i64;
        scrub.target_us = target.clamp(0, scrub.duration_us);
        self.queue_live_target();
    }

    pub fn update_relative(&mut self, delta_steps: i64, now_ms: u64) {
        let _ = now_ms;
        let Some(scrub) = &mut self.scrub else {
            return;
        };
        if scrub.finished || scrub.mode != AxisMode::Relative {
            return;
        }
        scrub.cumulative_steps = scrub.cumulative_steps.saturating_add(delta_steps);
        let delta_us = scrub.cumulative_steps as f64 * scrub.seek_step_ms as f64 * 1000.0;
        let target = (scrub.base_position_us as f64 + delta_us).round() as i64;
        scrub.target_us = target.clamp(0, scrub.duration_us);
        self.queue_live_target();
    }

    fn queue_live_target(&mut self) {
        let Some(scrub) = &self.scrub else {
            return;
        };
        if scrub.finished {
            return;
        }
        let target = scrub.target_us;
        if let Some(p) = &self.pending
            && p.scrub_id == scrub.id
            && p.target_us == target
        {
            return;
        }
        if scrub.last_sent_target == Some(target)
            && self
                .in_flight
                .as_ref()
                .is_none_or(|f| f.target_us == target)
        {
            self.pending = None;
            return;
        }
        self.pending = Some(PendingSeek {
            scrub_id: scrub.id,
            target_us: target,
            final_: false,
        });
    }

    pub fn on_close(&mut self, committed: bool, now_ms: u64) {
        let _ = now_ms;
        if self.scrub.is_none() {
            return;
        }
        if !committed {
            self.cancel_scrub();
            return;
        }
        let Some(scrub) = self.scrub.as_mut() else {
            return;
        };
        if scrub.finished {
            return;
        }
        scrub.finished = true;
        let target = scrub.target_us;
        let no_seek_needed = scrub.last_sent_target.is_none()
            && scrub.cumulative_steps == 0
            && target == scrub.base_position_us;
        if no_seek_needed {
            self.maybe_clear_finished();
            return;
        }
        if scrub.last_sent_target == Some(target) {
            self.pending = None;
            self.maybe_clear_finished();
            return;
        }
        self.pending = Some(PendingSeek {
            scrub_id: scrub.id,
            target_us: target,
            final_: true,
        });
    }

    /// Leave-zone handling for media axes: `undo` queues a restore to the opening
    /// position; otherwise cancel without final seek.
    pub fn on_leave(&mut self, undo: bool, now_ms: u64) {
        let _ = now_ms;
        if !undo {
            self.cancel_scrub();
            return;
        }
        let Some(scrub) = self.scrub.as_mut() else {
            return;
        };
        if scrub.finished {
            return;
        }
        scrub.finished = true;
        scrub.restoring = true;
        let restore = scrub.base_position_us;
        if scrub.last_sent_target.is_none() {
            // No seek ever left the daemon, so there is nothing to restore.
            self.pending = None;
            self.maybe_clear_finished();
            return;
        }
        if scrub.last_sent_target == Some(restore) {
            self.pending = None;
            self.maybe_clear_finished();
            return;
        }
        scrub.target_us = restore;
        self.pending = Some(PendingSeek {
            scrub_id: scrub.id,
            target_us: restore,
            final_: true,
        });
    }

    pub fn cancel_scrub(&mut self) {
        self.scrub = None;
        self.pending = None;
    }

    fn maybe_clear_finished(&mut self) {
        let Some(scrub) = &self.scrub else {
            return;
        };
        if !scrub.finished {
            return;
        }
        if self.in_flight.is_none() && self.pending.is_none() {
            self.scrub = None;
        }
    }

    pub fn on_seek_done(&mut self, command_id: u64, ok: bool, now_ms: u64) {
        let Some(flight) = self.in_flight.clone() else {
            return;
        };
        if flight.command_id != command_id {
            return;
        }
        self.in_flight = None;
        if ok && let Some(player) = self.player.as_mut() {
            // Keep the cached anchor coherent with our own committed target.
            player.snapshot.position_us = flight.target_us.clamp(0, player.snapshot.duration_us);
            player.sampled_at_ms = now_ms;
        }
        if let Some(scrub) = &mut self.scrub
            && scrub.id == flight.scrub_id
            && scrub.finished
        {
            // The final/restore seek may have been this command.
            if self.pending.is_none() {
                self.scrub = None;
                return;
            }
        }
        self.maybe_clear_finished();
    }

    /// Emit the next seek command if the throttle window and in-flight slot allow it.
    pub fn advance(&mut self, now_ms: u64) -> Option<SeekCommand> {
        if self.in_flight.is_some() {
            return None;
        }
        let pending = self.pending.clone()?;
        let final_ = pending.final_;
        if !final_
            && let Some(last) = self.last_send_ms
            && now_ms < last + SEEK_THROTTLE_MS
        {
            return None;
        }
        let (scrub_id, bus_name, track_id, duration_us, base_position_us) = {
            let scrub = self.scrub.as_ref()?;
            if scrub.id != pending.scrub_id {
                self.pending = None;
                return None;
            }
            (
                scrub.id,
                scrub.snapshot.bus_name.clone(),
                scrub.snapshot.track_id.clone(),
                scrub.duration_us,
                scrub.base_position_us,
            )
        };
        let target = pending.target_us.clamp(0, duration_us);
        let current = self.current_position(now_ms).unwrap_or(base_position_us);
        let fallback_offset = target.saturating_sub(current);
        self.next_command_id += 1;
        let command_id = self.next_command_id;
        self.in_flight = Some(InFlight {
            command_id,
            scrub_id,
            target_us: target,
        });
        self.last_send_ms = Some(now_ms);
        self.pending = None;
        if let Some(scrub) = self.scrub.as_mut() {
            scrub.last_sent_target = Some(target);
        }
        Some(SeekCommand {
            command_id,
            bus_name,
            track_id,
            target_us: target,
            fallback_offset_us: fallback_offset,
        })
    }

    /// Ingest an engine axis update for a media axis. Returns true if used.
    pub fn on_axis_update(&mut self, mode: AxisMode, update: &AxisUpdate, now_ms: u64) -> bool {
        match mode {
            AxisMode::Absolute => {
                self.update_absolute(update.value_pct, now_ms);
                true
            }
            AxisMode::Relative => {
                if update.delta_steps != 0 {
                    self.update_relative(update.delta_steps, now_ms);
                }
                true
            }
        }
    }
}

// ---------------------------------------------------------------------------
// zbus MPRIS2 worker
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct PlayerInfo {
    bus_name: String,
    owner: String,
    status: String,
    can_seek: bool,
    rate: f64,
    position_us: i64,
    track_id: String,
    title: String,
    url: String,
    length_us: Option<i64>,
    last_active_ms: u64,
}

impl PlayerInfo {
    fn seekable(&self) -> bool {
        self.can_seek
            && self.length_us.unwrap_or(0) > 0
            && !self.track_id.is_empty()
            && (self.status == "Playing" || self.status == "Paused")
    }

    fn to_snapshot(&self) -> PlayerSnapshot {
        PlayerSnapshot {
            bus_name: self.bus_name.clone(),
            owner: self.owner.clone(),
            track_id: self.track_id.clone(),
            title: self.title.clone(),
            url: self.url.clone(),
            duration_us: self.length_us.unwrap_or(0).max(0),
            position_us: self.position_us.max(0),
            playing: self.status == "Playing",
            rate: if self.rate.is_finite() && self.rate > 0.0 {
                self.rate
            } else {
                1.0
            },
        }
    }
}

fn select_player(
    players: &BTreeMap<String, PlayerInfo>,
    player_override: &str,
) -> Option<PlayerSnapshot> {
    if player_override != "auto" {
        return players
            .get(player_override)
            .filter(|p| p.seekable())
            .map(PlayerInfo::to_snapshot);
    }
    let playing = players
        .values()
        .filter(|p| p.seekable() && p.status == "Playing")
        .max_by(|a, b| {
            a.last_active_ms
                .cmp(&b.last_active_ms)
                .then_with(|| b.bus_name.cmp(&a.bus_name))
        });
    if let Some(p) = playing {
        return Some(p.to_snapshot());
    }
    players
        .values()
        .filter(|p| p.seekable() && p.status == "Paused")
        .max_by(|a, b| {
            a.last_active_ms
                .cmp(&b.last_active_ms)
                .then_with(|| b.bus_name.cmp(&a.bus_name))
        })
        .map(PlayerInfo::to_snapshot)
}

fn own_string(v: &OwnedVariant) -> Option<String> {
    String::try_from(v.clone()).ok()
}

fn own_i64(v: &OwnedVariant) -> Option<i64> {
    if let Ok(x) = i64::try_from(v.clone()) {
        return Some(x);
    }
    if let Ok(x) = u64::try_from(v.clone()) {
        return i64::try_from(x).ok();
    }
    if let Ok(x) = i32::try_from(v.clone()) {
        return Some(i64::from(x));
    }
    if let Ok(x) = u32::try_from(v.clone()) {
        return Some(i64::from(x));
    }
    None
}

fn own_bool(v: &OwnedVariant) -> Option<bool> {
    bool::try_from(v.clone()).ok()
}

fn own_f64(v: &OwnedVariant) -> Option<f64> {
    if let Ok(x) = f64::try_from(v.clone()) {
        return Some(x);
    }
    if let Ok(x) = i64::try_from(v.clone()) {
        return Some(x as f64);
    }
    if let Ok(x) = u64::try_from(v.clone()) {
        return Some(x as f64);
    }
    None
}

fn own_metadata(v: &OwnedVariant) -> Option<HashMap<String, OwnedVariant>> {
    HashMap::<String, OwnedVariant>::try_from(v.clone()).ok()
}

fn own_track_id(v: &OwnedVariant) -> Option<String> {
    own_string(v).or_else(|| {
        OwnedObjectPath::try_from(v.clone())
            .ok()
            .map(|p| p.to_string())
    })
}

fn parse_props(
    bus_name: &str,
    owner: String,
    props: HashMap<String, OwnedVariant>,
    prev: Option<&PlayerInfo>,
    now_ms: u64,
) -> PlayerInfo {
    let status = props
        .get("PlaybackStatus")
        .and_then(own_string)
        .unwrap_or_else(|| "Stopped".into());
    let can_seek = props.get("CanSeek").and_then(own_bool).unwrap_or(false);
    let rate = props.get("Rate").and_then(own_f64).unwrap_or(1.0);
    let mut position_us = props.get("Position").and_then(own_i64).unwrap_or(0);
    let mut track_id = String::new();
    let mut title = String::new();
    let mut url = String::new();
    let mut length_us = None;
    if let Some(md) = props.get("Metadata").and_then(own_metadata) {
        if let Some(v) = md.get("mpris:trackid") {
            track_id = own_track_id(v).unwrap_or_default();
        }
        if let Some(v) = md.get("xesam:title") {
            title = own_string(v).unwrap_or_default();
        }
        if let Some(v) = md.get("xesam:url") {
            url = own_string(v).unwrap_or_default();
        }
        if let Some(v) = md.get("mpris:length")
            && let Some(n) = own_i64(v)
            && n > 0
        {
            length_us = Some(n);
        }
    }
    // Browsers such as Firefox can briefly drop mpris:length after a seek while
    // the same track remains loaded; retain the last known duration for identity.
    let same_track =
        prev.is_some_and(|p| p.track_id == track_id && p.title == title && p.url == url);
    if length_us.is_none() && same_track {
        length_us = prev.and_then(|p| p.length_us);
    }
    // Firefox/YouTube may report Position=0 after a seek even while Seeked carried
    // the real target. Keep the previous anchor unless an explicit Seeked(0) or
    // track change replaces it.
    if position_us == 0
        && same_track
        && let Some(p) = prev
        && p.position_us > 0
    {
        position_us = p.position_us;
    }
    let active_changed = prev.is_none_or(|p| {
        p.status != status || p.track_id != track_id || p.title != title || p.url != url
    });
    PlayerInfo {
        bus_name: bus_name.to_string(),
        owner,
        status,
        can_seek,
        rate,
        position_us,
        track_id,
        title,
        url,
        length_us,
        last_active_ms: if active_changed || props.contains_key("Position") {
            now_ms
        } else {
            prev.map(|p| p.last_active_ms).unwrap_or(now_ms)
        },
    }
}

async fn get_props(
    conn: &zbus::Connection,
    bus_name: &str,
) -> zbus::Result<HashMap<String, OwnedVariant>> {
    let reply = conn
        .call_method(
            Some(bus_name),
            MPRIS_PATH,
            Some(PROPS_IFACE),
            "GetAll",
            &(PLAYER_IFACE,),
        )
        .await?;
    reply.body().deserialize::<HashMap<String, OwnedVariant>>()
}

async fn get_owner(conn: &zbus::Connection, bus_name: &str) -> zbus::Result<String> {
    let reply = conn
        .call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "GetNameOwner",
            &(bus_name,),
        )
        .await?;
    reply.body().deserialize::<String>()
}

async fn query_player(
    conn: &zbus::Connection,
    bus_name: &str,
    prev: Option<&PlayerInfo>,
    now_ms: u64,
) -> zbus::Result<PlayerInfo> {
    let owner = get_owner(conn, bus_name).await?;
    let props = get_props(conn, bus_name).await?;
    Ok(parse_props(bus_name, owner, props, prev, now_ms))
}

fn push_event(events: &Arc<Mutex<VecDeque<MediaEvent>>>, fd: RawFd, event: MediaEvent) {
    if let Ok(mut q) = events.lock() {
        q.push_back(event);
    }
    wake_eventfd(fd);
}

async fn do_seek(conn: &zbus::Connection, cmd: &SeekCommand) -> bool {
    let target = cmd.target_us.max(0);
    if let Ok(path) = ObjectPath::try_from(cmd.track_id.as_str()) {
        match conn
            .call_method(
                Some(cmd.bus_name.as_str()),
                MPRIS_PATH,
                Some(PLAYER_IFACE),
                "SetPosition",
                &(path, target),
            )
            .await
        {
            Ok(_) => return true,
            Err(zbus::Error::MethodError(..) | zbus::Error::FDO(..)) => {}
            // Timeouts and transport errors have an unknown outcome; do not risk
            // double-seeking by falling back to Seek(offset).
            Err(_) => return false,
        }
    }
    conn.call_method(
        Some(cmd.bus_name.as_str()),
        MPRIS_PATH,
        Some(PLAYER_IFACE),
        "Seek",
        &(cmd.fallback_offset_us,),
    )
    .await
    .is_ok()
}

async fn run_worker(
    player_override: String,
    cmd_rx: Receiver<WorkerCommand>,
    events: Arc<Mutex<VecDeque<MediaEvent>>>,
    wake_fd: RawFd,
) -> zbus::Result<()> {
    use zbus::MatchRule;
    use zbus::message::Type;

    let conn = zbus::connection::Builder::session()
        .method_timeout(std::time::Duration::from_secs(1))
        .build()
        .await?;
    let start = std::time::Instant::now();
    let now_ms = || start.elapsed().as_millis() as u64;

    let name_rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .interface("org.freedesktop.DBus")
        .member("NameOwnerChanged")
        .path("/org/freedesktop/DBus")
        .build()?;
    let props_rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .interface(PROPS_IFACE)
        .member("PropertiesChanged")
        .path(MPRIS_PATH)
        .build()?;
    let seek_rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .interface(PLAYER_IFACE)
        .member("Seeked")
        .path(MPRIS_PATH)
        .build()?;
    let mut name_stream =
        zbus::MessageStream::for_match_rule(name_rule, &conn, Some(NonZeroUsize::new(64).unwrap()))
            .await?
            .fuse();
    let mut props_stream = zbus::MessageStream::for_match_rule(
        props_rule,
        &conn,
        Some(NonZeroUsize::new(128).unwrap()),
    )
    .await?
    .fuse();
    let mut seek_stream =
        zbus::MessageStream::for_match_rule(seek_rule, &conn, Some(NonZeroUsize::new(64).unwrap()))
            .await?;

    let mut players: BTreeMap<String, PlayerInfo> = BTreeMap::new();
    let mut last_emitted: Option<Option<PlayerSnapshot>> = None;

    let emit_selected = |players: &BTreeMap<String, PlayerInfo>,
                         last_emitted: &mut Option<Option<PlayerSnapshot>>,
                         events: &Arc<Mutex<VecDeque<MediaEvent>>>| {
        let snap = select_player(players, &player_override);
        if *last_emitted != Some(snap.clone()) {
            *last_emitted = Some(snap.clone());
            push_event(events, wake_fd, MediaEvent::Player(snap));
        }
    };

    // Initial enumeration/list.
    let reply = conn
        .call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "ListNames",
            &(),
        )
        .await?;
    let names: Vec<String> = reply.body().deserialize()?;
    for name in names.into_iter().filter(|n| n.starts_with(MEDIA_PREFIX)) {
        if let Ok(info) = query_player(&conn, &name, None, now_ms()).await {
            players.insert(name, info);
        }
    }
    emit_selected(&players, &mut last_emitted, &events);

    loop {
        futures_util::select! {
            msg = name_stream.next().fuse() => {
                let Some(Ok(msg)) = msg else { break; };
                let Ok((name, _old, new)) = msg.body().deserialize::<(String, String, String)>() else { continue; };
                if !name.starts_with(MEDIA_PREFIX) { continue; }
                if new.is_empty() {
                    players.remove(&name);
                } else {
                    let prev = players.get(&name);
                    if let Ok(info) = query_player(&conn, &name, prev, now_ms()).await {
                        players.insert(name, info);
                    }
                }
                emit_selected(&players, &mut last_emitted, &events);
            }
            msg = props_stream.next().fuse() => {
                let Some(Ok(msg)) = msg else { break; };
                let Ok((iface, _changed, _invalidated)) = msg.body().deserialize::<(String, HashMap<String, OwnedVariant>, Vec<String>)>() else { continue; };
                if iface != PLAYER_IFACE { continue; }
                let Some(sender) = msg.header().sender().map(|s| s.to_string()) else { continue; };
                let Some(bus) = players.iter().find(|(_, p)| p.owner == sender).map(|(k, _)| k.clone()) else { continue; };
                let prev = players.get(&bus);
                if let Ok(info) = query_player(&conn, &bus, prev, now_ms()).await {
                    players.insert(bus, info);
                }
                emit_selected(&players, &mut last_emitted, &events);
            }
            msg = seek_stream.next().fuse() => {
                let Some(Ok(msg)) = msg else { break; };
                let Some(sender) = msg.header().sender().map(|s| s.to_string()) else { continue; };
                let Some(bus) = players.iter().find(|(_, p)| p.owner == sender).map(|(k, _)| k.clone()) else { continue; };
                let Ok((position,)) = msg.body().deserialize::<(i64,)>() else { continue; };
                if let Some(p) = players.get_mut(&bus) {
                    p.position_us = position.max(0);
                    p.last_active_ms = now_ms();
                }
                emit_selected(&players, &mut last_emitted, &events);
            }
            cmd = cmd_rx.recv().fuse() => {
                match cmd {
                    Ok(WorkerCommand::Seek(cmd)) => {
                        let ok = do_seek(&conn, &cmd).await;
                        if ok && let Some(p) = players.get_mut(&cmd.bus_name) {
                            p.position_us = cmd.target_us.max(0);
                        }
                        push_event(&events, wake_fd, MediaEvent::SeekDone { command_id: cmd.command_id, ok });
                        // Do not emit a position snapshot just because of our own seek;
                        // the controller already knows the target and players emit Seeked.
                    }
                    Ok(WorkerCommand::Shutdown) | Err(_) => break,
                }
            }
        }
    }
    Ok(())
}

// Replace the initial thread closure's worker_loop call with run_worker by wrapper.
async fn worker_entry(
    player_override: String,
    cmd_rx: Receiver<WorkerCommand>,
    events: Arc<Mutex<VecDeque<MediaEvent>>>,
    wake_fd: RawFd,
) -> zbus::Result<()> {
    run_worker(player_override, cmd_rx, events, wake_fd).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::AxisUpdate;

    fn snap() -> PlayerSnapshot {
        PlayerSnapshot {
            bus_name: "org.mpris.MediaPlayer2.mock".into(),
            owner: ":1.42".into(),
            track_id: "/org/mpris/MediaPlayer2/Track/1".into(),
            title: "Video".into(),
            url: "https://example.test/video".into(),
            duration_us: 200_000_000,
            position_us: 10_000_000,
            playing: true,
            rate: 1.0,
        }
    }

    #[test]
    fn position_extrapolates_while_playing_and_freezes_when_paused() {
        let mut c = MediaController::new();
        c.on_player(Some(snap()), 1_000);
        c.open(0, true, AxisMode::Absolute, 5000, "Seek", 1_000);
        assert_eq!(c.scrub.as_ref().unwrap().base_position_us, 10_000_000);
        assert_eq!(c.popup().unwrap().preview_us, 10_000_000);
        c.update_absolute(50.0, 2_000);
        assert_eq!(c.scrub.as_ref().unwrap().target_us, 100_000_000);
        let mut paused = snap();
        paused.playing = false;
        c.on_player(Some(paused), 3_000);
        assert_eq!(c.popup().unwrap().preview_us, 100_000_000);
        // A cached player anchor is only used for the next gesture.
        c.cancel_scrub();
        c.open(0, true, AxisMode::Absolute, 5000, "Seek", 5_000);
        assert_eq!(c.scrub.as_ref().unwrap().base_position_us, 10_000_000);
    }

    #[test]
    fn absolute_scrub_throttles_coalesces_and_sends_final_immediately() {
        let mut c = MediaController::new();
        c.on_player(Some(snap()), 1_000);
        assert!(c.open(0, true, AxisMode::Absolute, 5000, "Seek", 1_000));
        c.update_absolute(50.0, 1_000);
        let cmd1 = c.advance(1_000).unwrap();
        assert_eq!(cmd1.target_us, 100_000_000);
        assert_eq!(cmd1.bus_name, "org.mpris.MediaPlayer2.mock");
        assert!(c.advance(1_005).is_none(), "only one seek in flight");
        // A second update while in flight is coalesced to the latest target.
        c.update_absolute(60.0, 1_020);
        c.update_absolute(70.0, 1_030);
        assert!(c.advance(1_030).is_none());
        c.on_seek_done(cmd1.command_id, true, 1_035);
        // Throttle window not elapsed yet; next_deadline reports it.
        assert!(c.advance(1_040).is_none());
        assert_eq!(c.next_deadline_ms(), Some(1_080));
        let cmd2 = c.advance(1_080).unwrap();
        assert_eq!(cmd2.target_us, 140_000_000);
        // Release while cmd2 is in flight queues the final target and sends after ack.
        c.update_absolute(80.0, 1_090);
        c.on_close(true, 1_095);
        assert!(c.popup().is_none());
        assert!(c.advance(1_096).is_none(), "in-flight seek blocks final");
        c.on_seek_done(cmd2.command_id, true, 1_100);
        let cmd3 = c.advance(1_101).expect("final seek flushes immediately");
        assert_eq!(cmd3.target_us, 160_000_000);
        c.on_seek_done(cmd3.command_id, true, 1_110);
        assert!(!c.scrub_active());
        assert!(c.advance(1_200).is_none());
    }

    #[test]
    fn relative_scrub_uses_fixed_time_steps_and_clamps() {
        let mut c = MediaController::new();
        c.on_player(Some(snap()), 0);
        c.open(0, true, AxisMode::Relative, 5000, "Seek", 0);
        let upd = |delta: i64| AxisUpdate {
            value: 0.0,
            value_pct: 0.0,
            steps: delta.unsigned_abs() as u32,
            delta_steps: delta,
            delta_pct: 0.0,
        };
        assert!(c.on_axis_update(AxisMode::Relative, &upd(2), 0));
        assert_eq!(c.scrub.as_ref().unwrap().target_us, 20_000_000);
        let cmd = c.advance(0).unwrap();
        assert_eq!(cmd.target_us, 20_000_000);
        c.on_seek_done(cmd.command_id, true, 10);
        // +100 steps would be +500 s, clamped to the end of the 200 s track.
        c.on_axis_update(AxisMode::Relative, &upd(100), 20);
        assert_eq!(c.scrub.as_ref().unwrap().target_us, 200_000_000);
        let cmd = c.advance(100).unwrap();
        assert_eq!(cmd.target_us, 200_000_000);
        c.on_seek_done(cmd.command_id, true, 110);
        c.on_close(true, 120);
        c.on_seek_done(999, true, 130); // stale ack ignored
        assert_eq!(c.popup(), None);
    }

    #[test]
    fn cancel_and_leave_undo_semantics() {
        let mut c = MediaController::new();
        c.on_player(Some(snap()), 0);
        c.open(0, true, AxisMode::Absolute, 5000, "Seek", 0);
        c.update_absolute(25.0, 0);
        let cmd1 = c.advance(0).unwrap();
        assert_eq!(cmd1.target_us, 50_000_000);
        c.on_seek_done(cmd1.command_id, true, 10);
        // Cancel (pause/reload/quit) drops pending targets without undo.
        c.update_absolute(75.0, 20);
        c.on_close(false, 20);
        assert!(!c.scrub_active());
        assert!(c.advance(200).is_none());

        // Leave with undo: cancels pending drag target and restores opening position.
        c.open(0, true, AxisMode::Absolute, 5000, "Seek", 100);
        c.update_absolute(25.0, 100);
        let cmd = c.advance(100).unwrap();
        assert_eq!(cmd.target_us, 50_000_000);
        c.on_seek_done(cmd.command_id, true, 110);
        c.update_absolute(75.0, 120);
        c.on_leave(true, 125);
        assert!(c.popup().is_none());
        let restore = c.advance(126).expect("restore bypasses throttle");
        // Cache anchor was 50 s from the previous committed seek at t=10 ms;
        // opening at t=100 ms extrapolates to 50.09 s.
        assert_eq!(restore.target_us, 50_090_000);
        c.on_seek_done(restore.command_id, true, 130);
        assert!(!c.scrub_active());

        // Leave without undo drops everything.
        c.open(0, true, AxisMode::Absolute, 5000, "Seek", 200);
        c.update_absolute(50.0, 200);
        let cmd = c.advance(210).unwrap();
        c.on_leave(false, 215);
        assert!(!c.scrub_active());
        c.on_seek_done(cmd.command_id, true, 210);
        assert!(c.advance(300).is_none());

        // Undo with no seek sent does not issue a restore, even if the drag target
        // changed while throttled and was never dispatched.
        c.open(0, true, AxisMode::Absolute, 5000, "Seek", 400);
        c.update_absolute(80.0, 400);
        c.on_leave(true, 405);
        assert!(!c.scrub_active());
        assert!(c.advance(500).is_none());
    }

    #[test]
    fn track_or_player_change_cancels_active_scrub() {
        let mut c = MediaController::new();
        c.on_player(Some(snap()), 0);
        c.open(0, true, AxisMode::Absolute, 5000, "Seek", 0);
        c.update_absolute(30.0, 0);
        let mut changed = snap();
        changed.track_id = "/org/mpris/MediaPlayer2/Track/2".into();
        c.on_player(Some(changed), 10);
        assert!(!c.scrub_active());
        assert!(c.advance(1000).is_none());

        // Same track with a missing length snapshot is handled by the worker; the
        // controller validates the snapshot it receives.
        c.on_player(Some(snap()), 20);
        c.open(0, true, AxisMode::Absolute, 5000, "Seek", 20);
        c.on_player(None, 30);
        assert!(!c.scrub_active());
    }

    #[test]
    fn open_without_player_is_inert_and_popup_fallback_uses_label() {
        let mut c = MediaController::new();
        assert!(!c.open(0, true, AxisMode::Absolute, 5000, "Seek", 0));
        c.on_player(Some(snap()), 0);
        let mut no_title = snap();
        no_title.title.clear();
        c.on_player(Some(no_title), 10);
        assert!(c.open(0, true, AxisMode::Absolute, 5000, "Seek", 10));
        assert_eq!(c.popup().unwrap().title, "Seek");
    }

    #[test]
    fn player_selection_prefers_playing_then_recent_paused_and_honors_override() {
        let info = |bus: &str, status: &str, last: u64| PlayerInfo {
            bus_name: bus.into(),
            owner: ":1.1".into(),
            status: status.into(),
            can_seek: true,
            rate: 1.0,
            position_us: 0,
            track_id: "/t".into(),
            title: bus.into(),
            url: String::new(),
            length_us: Some(100),
            last_active_ms: last,
        };
        let mut players = BTreeMap::new();
        players.insert(
            "org.mpris.MediaPlayer2.a".into(),
            info("org.mpris.MediaPlayer2.a", "Paused", 50),
        );
        players.insert(
            "org.mpris.MediaPlayer2.b".into(),
            info("org.mpris.MediaPlayer2.b", "Paused", 90),
        );
        // Recent paused wins when nothing is playing.
        assert_eq!(
            select_player(&players, "auto").unwrap().bus_name,
            "org.mpris.MediaPlayer2.b"
        );
        players.insert(
            "org.mpris.MediaPlayer2.c".into(),
            info("org.mpris.MediaPlayer2.c", "Playing", 10),
        );
        assert_eq!(
            select_player(&players, "auto").unwrap().bus_name,
            "org.mpris.MediaPlayer2.c"
        );
        players
            .get_mut("org.mpris.MediaPlayer2.c")
            .unwrap()
            .can_seek = false;
        assert_eq!(
            select_player(&players, "auto").unwrap().bus_name,
            "org.mpris.MediaPlayer2.b"
        );
        assert_eq!(
            select_player(&players, "org.mpris.MediaPlayer2.a")
                .unwrap()
                .bus_name,
            "org.mpris.MediaPlayer2.a"
        );
        assert!(select_player(&players, "org.mpris.MediaPlayer2.c").is_none());
        assert!(select_player(&players, "org.mpris.MediaPlayer2.missing").is_none());
    }

    #[test]
    fn metadata_parse_preserves_length_after_same_track_metadata_refresh() {
        let mut props: HashMap<String, OwnedVariant> = HashMap::new();
        props.insert(
            "PlaybackStatus".into(),
            OwnedVariant::from(zbus::Str::from("Playing")),
        );
        props.insert("CanSeek".into(), OwnedVariant::from(true));
        props.insert("Rate".into(), OwnedVariant::from(1.0f64));
        props.insert("Position".into(), OwnedVariant::from(5_000_000i64));
        let mut md: HashMap<String, OwnedVariant> = HashMap::new();
        md.insert(
            "mpris:trackid".into(),
            OwnedVariant::from(ObjectPath::try_from("/track/1").unwrap()),
        );
        md.insert(
            "xesam:title".into(),
            OwnedVariant::from(zbus::Str::from("Song")),
        );
        md.insert("mpris:length".into(), OwnedVariant::from(120_000_000i64));
        props.insert("Metadata".into(), OwnedVariant::from(md));
        let p1 = parse_props(
            "org.mpris.MediaPlayer2.x",
            ":1.2".into(),
            props.clone(),
            None,
            0,
        );
        assert_eq!(p1.length_us, Some(120_000_000));
        // Simulate the length key disappearing while the track identity is unchanged.
        let mut md2: HashMap<String, OwnedVariant> = HashMap::new();
        md2.insert(
            "mpris:trackid".into(),
            OwnedVariant::from(ObjectPath::try_from("/track/1").unwrap()),
        );
        md2.insert(
            "xesam:title".into(),
            OwnedVariant::from(zbus::Str::from("Song")),
        );
        props.insert("Metadata".into(), OwnedVariant::from(md2));
        props.insert("Position".into(), OwnedVariant::from(0i64));
        let p2 = parse_props(
            "org.mpris.MediaPlayer2.x",
            ":1.2".into(),
            props,
            Some(&p1),
            10,
        );
        assert_eq!(p2.length_us, Some(120_000_000));
        assert_eq!(p2.position_us, 5_000_000);
    }
}
