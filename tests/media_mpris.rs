//! Private-session-bus mock MPRIS2 integration test. Run via tests/media-mpris.sh
//! (dbus-run-session) so it never touches the owner's session bus or real players.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use touchpad_toolkit::media::{MediaEvent, MediaService, SeekCommand};
use zbus::connection::Builder as ConnectionBuilder;
use zbus::object_server::SignalEmitter;
use zbus::{ObjectPath, OwnedVariant, interface};

#[derive(Default)]
struct Record {
    set_positions: Mutex<Vec<(String, i64)>>,
    seek_offsets: Mutex<Vec<(String, i64)>>,
}

struct MockPlayer {
    bus_name: String,
    status: &'static str,
    can_seek: bool,
    position_us: Mutex<i64>,
    length_us: i64,
    fail_set_position: bool,
    record: Arc<Record>,
}

#[interface(name = "org.mpris.MediaPlayer2.Player")]
impl MockPlayer {
    #[zbus(property)]
    fn playback_status(&self) -> String {
        self.status.to_string()
    }
    #[zbus(property)]
    fn can_seek(&self) -> bool {
        self.can_seek
    }
    #[zbus(property)]
    fn rate(&self) -> f64 {
        1.0
    }
    #[zbus(property)]
    fn position(&self) -> i64 {
        *self.position_us.lock().unwrap()
    }
    #[zbus(property)]
    fn metadata(&self) -> HashMap<String, OwnedVariant> {
        let mut m: HashMap<String, OwnedVariant> = HashMap::new();
        m.insert(
            "mpris:trackid".into(),
            OwnedVariant::from(ObjectPath::try_from("/org/mpris/MediaPlayer2/track1").unwrap()),
        );
        m.insert(
            "xesam:title".into(),
            OwnedVariant::from(zbus::Str::from(format!("Track {}", self.bus_name))),
        );
        m.insert(
            "xesam:url".into(),
            OwnedVariant::from(zbus::Str::from("https://example.test/video")),
        );
        m.insert("mpris:length".into(), OwnedVariant::from(self.length_us));
        m
    }

    async fn set_position(
        &self,
        track_id: ObjectPath<'_>,
        position: i64,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> zbus::fdo::Result<()> {
        if self.fail_set_position {
            return Err(zbus::fdo::Error::Failed("mock SetPosition failure".into()));
        }
        if position < 0 || position > self.length_us {
            return Err(zbus::fdo::Error::InvalidArgs(
                "position out of range".into(),
            ));
        }
        let _ = track_id;
        *self.position_us.lock().unwrap() = position;
        self.record
            .set_positions
            .lock()
            .unwrap()
            .push((self.bus_name.clone(), position));
        let _ = Self::seeked(&emitter, position).await;
        Ok(())
    }

    fn seek(&self, offset: i64) -> zbus::fdo::Result<()> {
        let mut pos = self.position_us.lock().unwrap();
        *pos = (*pos + offset).clamp(0, self.length_us);
        self.record
            .seek_offsets
            .lock()
            .unwrap()
            .push((self.bus_name.clone(), offset));
        Ok(())
    }

    #[zbus(signal)]
    async fn seeked(emitter: &SignalEmitter<'_>, position: i64) -> zbus::Result<()>;
}

fn spawn_player(
    bus_name: &'static str,
    status: &'static str,
    fail_set_position: bool,
    record: Arc<Record>,
    ready: std::sync::mpsc::Sender<()>,
) {
    std::thread::spawn(move || {
        let result = zbus::block_on(async move {
            let conn = ConnectionBuilder::session()
                .name(bus_name)
                .serve_at(
                    "/org/mpris/MediaPlayer2",
                    MockPlayer {
                        bus_name: bus_name.to_string(),
                        status,
                        can_seek: true,
                        position_us: Mutex::new(10_000_000),
                        length_us: 200_000_000,
                        fail_set_position,
                        record,
                    },
                )
                .build()
                .await?;
            ready.send(()).unwrap();
            // Keep the service executor alive while requests are handled. The test
            // process exits after the test; this thread owns only a private bus.
            let _ = conn;
            std::future::pending::<()>().await;
            Ok::<(), zbus::Error>(())
        });
        if let Err(e) = result {
            eprintln!("mock player error: {e}");
        }
    });
}

fn wait_for_player(
    service: &MediaService,
    want_bus: &str,
) -> Option<touchpad_toolkit::media::PlayerSnapshot> {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        for ev in service.poll_events() {
            if let MediaEvent::Player(Some(snap)) = ev
                && snap.bus_name == want_bus
            {
                return Some(snap);
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    None
}

fn wait_for_position_and_seek_done(
    service: &MediaService,
    command_id: u64,
    want_bus: &str,
    min_us: i64,
) -> (Option<bool>, Option<i64>) {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut done = None;
    let mut pos = None;
    while Instant::now() < deadline && (done.is_none() || pos.is_none()) {
        for ev in service.poll_events() {
            match ev {
                MediaEvent::SeekDone { command_id: id, ok } if id == command_id => {
                    done = Some(ok);
                }
                MediaEvent::Player(Some(snap))
                    if snap.bus_name == want_bus && snap.position_us >= min_us =>
                {
                    pos = Some(snap.position_us);
                }
                _ => {}
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    (done, pos)
}

fn wait_for_seek_done(service: &MediaService, command_id: u64) -> Option<bool> {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        for ev in service.poll_events() {
            if let MediaEvent::SeekDone { command_id: id, ok } = ev
                && id == command_id
            {
                return Some(ok);
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    None
}

#[test]
#[ignore = "requires private dbus-run-session; run tests/media-mpris.sh"]
fn mock_mpris_selection_setposition_and_seek_fallback() {
    assert!(
        std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some(),
        "run under dbus-run-session"
    );
    let record = Arc::new(Record::default());
    let (tx, rx) = std::sync::mpsc::channel();
    spawn_player(
        "org.mpris.MediaPlayer2.mockpaused",
        "Paused",
        false,
        Arc::clone(&record),
        tx.clone(),
    );
    spawn_player(
        "org.mpris.MediaPlayer2.mockplaying",
        "Playing",
        false,
        Arc::clone(&record),
        tx.clone(),
    );
    spawn_player(
        "org.mpris.MediaPlayer2.mockfallback",
        "Stopped",
        true,
        Arc::clone(&record),
        tx,
    );
    rx.recv_timeout(Duration::from_secs(5)).unwrap();
    rx.recv_timeout(Duration::from_secs(5)).unwrap();
    rx.recv_timeout(Duration::from_secs(5)).unwrap();

    let mut service = MediaService::start("auto".into()).expect("start media worker");
    let selected = wait_for_player(&service, "org.mpris.MediaPlayer2.mockplaying")
        .expect("auto selection should choose the seekable playing player");
    assert_eq!(selected.duration_us, 200_000_000);
    assert_eq!(selected.title, "Track org.mpris.MediaPlayer2.mockplaying");

    assert!(service.send_seek(SeekCommand {
        command_id: 1,
        bus_name: "org.mpris.MediaPlayer2.mockplaying".into(),
        track_id: selected.track_id.clone(),
        target_us: 30_000_000,
        fallback_offset_us: 0,
    }));
    let (done, pos) = wait_for_position_and_seek_done(
        &service,
        1,
        "org.mpris.MediaPlayer2.mockplaying",
        30_000_000,
    );
    assert_eq!(done, Some(true));
    assert!(
        pos.is_some(),
        "Seeked signal should update the worker snapshot"
    );
    {
        let calls = record.set_positions.lock().unwrap();
        assert_eq!(
            calls.as_slice(),
            &[("org.mpris.MediaPlayer2.mockplaying".to_string(), 30_000_000)]
        );
    }

    // SetPosition failure falls back to Seek with the controller-provided offset.
    assert!(service.send_seek(SeekCommand {
        command_id: 2,
        bus_name: "org.mpris.MediaPlayer2.mockfallback".into(),
        track_id: "/org/mpris/MediaPlayer2/track1".into(),
        target_us: 25_000_000,
        fallback_offset_us: 15_000_000,
    }));
    assert_eq!(wait_for_seek_done(&service, 2), Some(true));
    {
        let calls = record.seek_offsets.lock().unwrap();
        assert_eq!(
            calls.as_slice(),
            &[(
                "org.mpris.MediaPlayer2.mockfallback".to_string(),
                15_000_000
            )]
        );
    }
    service.shutdown();
}
