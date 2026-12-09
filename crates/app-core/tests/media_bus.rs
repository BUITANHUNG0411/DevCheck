//! Bus-level MPRIS scenarios against a private `dbus-daemon` and fake players.
//!
//! The test never touches the host session bus: it starts its own daemon on a
//! temporary socket, binds the monitor to that explicit address, and serves fake
//! `org.mpris.MediaPlayer2.*` players. It requires `dbus-daemon` on PATH.

use devdeck_core::App;
use devdeck_core::media::{self, Monitor, NowPlaying};
use std::{
    collections::HashMap,
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use zbus::{OwnedObjectPath, OwnedVariant, Variant, connection::Builder, interface};

const OBJECT_PATH: &str = "/org/mpris/MediaPlayer2";
const WAIT: Duration = Duration::from_secs(90);
const MAX_CONCURRENT_READS: usize = 8;

/// Every playback method call received by a fake player. The monitor is
/// read-only, so this must stay empty.
static PLAYER_METHOD_CALLS: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn reject_player_method(name: &str) -> zbus::fdo::Result<()> {
    PLAYER_METHOD_CALLS.lock().unwrap().push(name.to_owned());
    Err(zbus::fdo::Error::Failed(format!(
        "{name} is not available to the read-only monitor"
    )))
}

fn assert_no_player_method_calls() {
    let calls = PLAYER_METHOD_CALLS.lock().unwrap();
    assert!(
        calls.is_empty(),
        "read-only monitor called player methods: {calls:?}"
    );
}

#[derive(Clone)]
enum ArtistField {
    Missing,
    Scalar(String),
    List(Vec<String>),
}

#[derive(Clone)]
struct PlayerData {
    status: String,
    metadata_read_fails: bool,
    title: Option<String>,
    artist: ArtistField,
    album: Option<String>,
    length_us: Option<i64>,
    track_id: Option<String>,
}

struct FakePlayer {
    data: Arc<Mutex<PlayerData>>,
}

impl FakePlayer {
    fn new(status: &str, title: &str, artist: &[&str]) -> (Self, Arc<Mutex<PlayerData>>) {
        let data = Arc::new(Mutex::new(PlayerData {
            status: status.to_owned(),
            metadata_read_fails: false,
            title: Some(title.to_owned()),
            artist: ArtistField::List(artist.iter().map(|s| (*s).to_owned()).collect()),
            album: None,
            length_us: None,
            track_id: None,
        }));
        (
            Self {
                data: Arc::clone(&data),
            },
            data,
        )
    }
}

#[interface(name = "org.mpris.MediaPlayer2.Player")]
impl FakePlayer {
    #[zbus(property)]
    fn playback_status(&self) -> String {
        self.data.lock().unwrap().status.clone()
    }

    #[zbus(property)]
    fn metadata(&self) -> zbus::fdo::Result<HashMap<String, OwnedVariant>> {
        let data = self.data.lock().unwrap();
        if data.metadata_read_fails {
            return Err(zbus::fdo::Error::Failed(
                "player disappeared while reading metadata".into(),
            ));
        }
        let mut map = HashMap::new();
        if let Some(title) = &data.title {
            map.insert(
                "xesam:title".to_owned(),
                OwnedVariant::try_from(Variant::from(title.clone())).unwrap(),
            );
        }
        match &data.artist {
            ArtistField::Missing => {}
            ArtistField::Scalar(artist) => {
                map.insert(
                    "xesam:artist".to_owned(),
                    OwnedVariant::try_from(Variant::from(artist.clone())).unwrap(),
                );
            }
            ArtistField::List(artists) => {
                map.insert(
                    "xesam:artist".to_owned(),
                    OwnedVariant::try_from(Variant::from(artists.clone())).unwrap(),
                );
            }
        }
        if let Some(album) = &data.album {
            map.insert(
                "xesam:album".to_owned(),
                OwnedVariant::try_from(Variant::from(album.clone())).unwrap(),
            );
        }
        if let Some(length_us) = data.length_us {
            map.insert(
                "mpris:length".to_owned(),
                OwnedVariant::try_from(Variant::from(length_us)).unwrap(),
            );
        }
        if let Some(track_id) = &data.track_id {
            let path = OwnedObjectPath::try_from(track_id.as_str()).unwrap();
            map.insert(
                "mpris:trackid".to_owned(),
                OwnedVariant::try_from(Variant::from(path)).unwrap(),
            );
        }
        Ok(map)
    }

    fn play(&self) -> zbus::fdo::Result<()> {
        reject_player_method("Play")
    }

    fn pause(&self) -> zbus::fdo::Result<()> {
        reject_player_method("Pause")
    }

    fn play_pause(&self) -> zbus::fdo::Result<()> {
        reject_player_method("PlayPause")
    }

    fn stop(&self) -> zbus::fdo::Result<()> {
        reject_player_method("Stop")
    }

    fn next(&self) -> zbus::fdo::Result<()> {
        reject_player_method("Next")
    }

    fn previous(&self) -> zbus::fdo::Result<()> {
        reject_player_method("Previous")
    }

    fn seek(&self, _offset_us: i64) -> zbus::fdo::Result<()> {
        reject_player_method("Seek")
    }

    fn set_position(&self, _track_id: OwnedObjectPath, _position_us: i64) -> zbus::fdo::Result<()> {
        reject_player_method("SetPosition")
    }

    fn open_uri(&self, _uri: String) -> zbus::fdo::Result<()> {
        reject_player_method("OpenUri")
    }
}

/// Fake player whose `PlaybackStatus` has a wrong D-Bus type.
struct WrongStatusPlayer;

#[interface(name = "org.mpris.MediaPlayer2.Player")]
impl WrongStatusPlayer {
    #[zbus(property)]
    fn playback_status(&self) -> i32 {
        1
    }
}

/// Fake player whose `Metadata` has a wrong D-Bus type.
struct WrongMetadataPlayer;

#[interface(name = "org.mpris.MediaPlayer2.Player")]
impl WrongMetadataPlayer {
    #[zbus(property)]
    fn playback_status(&self) -> String {
        "Playing".to_owned()
    }

    #[zbus(property)]
    fn metadata(&self) -> String {
        "not a metadata map".to_owned()
    }
}

/// Fake player whose `PlaybackStatus` read is held open. It counts in-flight
/// reads, records the peak, and optionally never answers.
struct GatedPlayer {
    status: &'static str,
    hold: Duration,
    stall: bool,
    in_flight: Arc<AtomicUsize>,
    peak: Arc<AtomicUsize>,
}

/// zbus runs property handlers outside Tokio, so the hold uses a thread timer
/// and a oneshot channel instead of `tokio::time::sleep`.
async fn hold_for(hold: Duration) {
    let (done, wait) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        std::thread::sleep(hold);
        let _ = done.send(());
    });
    let _ = wait.await;
}

struct InFlightGuard(Arc<AtomicUsize>);

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

#[interface(name = "org.mpris.MediaPlayer2.Player")]
impl GatedPlayer {
    #[zbus(property)]
    async fn playback_status(&self) -> String {
        let now = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
        self.peak.fetch_max(now, Ordering::SeqCst);
        let _guard = InFlightGuard(Arc::clone(&self.in_flight));
        if self.stall {
            std::future::pending::<()>().await;
        }
        hold_for(self.hold).await;
        self.status.to_owned()
    }

    #[zbus(property)]
    fn metadata(&self) -> HashMap<String, OwnedVariant> {
        HashMap::from([(
            "xesam:title".to_owned(),
            OwnedVariant::try_from(Variant::from("Gated".to_owned())).unwrap(),
        )])
    }
}

struct PrivateBus {
    address: String,
    socket: PathBuf,
    child: Option<Child>,
}

impl PrivateBus {
    fn pending(dir: &Path) -> Self {
        let socket = dir.join("bus");
        let address = format!("unix:path={}", socket.display());
        Self {
            address,
            socket,
            child: None,
        }
    }

    fn wait_for_socket(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let exited = self
                .child
                .as_mut()
                .and_then(|c| c.try_wait().ok().flatten());
            if let Some(status) = exited {
                panic!("private dbus-daemon exited early with {status}");
            }
            if self.socket.exists() && UnixStream::connect(&self.socket).is_ok() {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "private bus socket never appeared"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = std::fs::remove_file(&self.socket);
    }

    fn restart(&mut self) {
        let child = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--nopidfile", "--address"])
            .arg(&self.address)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("restart private dbus-daemon");
        self.child = Some(child);
        self.wait_for_socket();
    }
}

impl Drop for PrivateBus {
    fn drop(&mut self) {
        self.stop();
    }
}

async fn serve_player(address: &str, bus_name: &str, player: FakePlayer) -> zbus::Connection {
    Builder::address(address)
        .name(bus_name)
        .serve_at(OBJECT_PATH, player)
        .build()
        .await
        .expect("connect fake player")
}

async fn serve_gated(address: &str, bus_name: &str, player: GatedPlayer) -> zbus::Connection {
    Builder::address(address)
        .name(bus_name)
        .serve_at(OBJECT_PATH, player)
        .build()
        .await
        .expect("connect gated fake player")
}

async fn serve_name_only(address: &str, bus_name: &str) -> zbus::Connection {
    Builder::address(address)
        .name(bus_name)
        .build()
        .await
        .expect("connect bare bus name")
}

/// Polls `read` until `predicate` holds or `WAIT` elapses.
async fn wait_until(
    what: &str,
    read: impl Fn() -> NowPlaying,
    predicate: impl Fn(&NowPlaying) -> bool,
) {
    let deadline = Instant::now() + WAIT;
    loop {
        let current = read();
        if predicate(&current) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {what}; last snapshot: {current:?}"
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

async fn wait_for(monitor: &Monitor, what: &str, predicate: impl Fn(&NowPlaying) -> bool) {
    wait_until(what, || monitor.current(), predicate).await;
}

async fn wait_for_app(app: &App, what: &str, predicate: impl Fn(&NowPlaying) -> bool) {
    wait_until(what, || app.now_playing(), predicate).await;
}

fn track_of(snapshot: &NowPlaying) -> Option<&media::Track> {
    match snapshot {
        NowPlaying::Ready { track } => track.as_ref(),
        NowPlaying::Unavailable => None,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mpris_monitor_selects_playing_player_in_second_window() {
    let dir = tempfile::tempdir().unwrap();
    let mut bus = PrivateBus::pending(dir.path());
    bus.restart();

    let (paused, _) = FakePlayer::new("Paused", "Paused song", &[]);
    let mut builder = Builder::address(bus.address.as_str()).serve_at(OBJECT_PATH, paused);
    for index in 0..64 {
        builder = builder.name(format!("org.mpris.MediaPlayer2.early{index:02}"));
    }
    let _paused = builder.build().await.expect("connect fake paused players");
    let (playing, _) = FakePlayer::new("Playing", "Playing song", &[]);
    let _playing = serve_player(&bus.address, "org.mpris.MediaPlayer2.late", playing).await;

    let monitor = Monitor::start_at(&bus.address);
    wait_for(&monitor, "first scan window", |s| {
        let Some(track) = track_of(s) else {
            return false;
        };
        assert_eq!(track.player, "early00");
        true
    })
    .await;
    wait_for(&monitor, "playing source in the second scan window", |s| {
        track_of(s).is_some_and(|t| t.player == "late" && t.state == media::PlaybackState::Playing)
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mpris_monitor_selects_reconnects_and_reports_absent_bus() {
    let dir = tempfile::tempdir().unwrap();
    let mut bus = PrivateBus::pending(dir.path());

    // Startup absent bus: a real connection attempt fails and reports
    // unavailable, then the monitor connects once the bus starts.
    let monitor = Monitor::start_at(&bus.address);
    let deadline = Instant::now() + WAIT;
    while monitor.failed_connections() == 0 {
        assert!(
            Instant::now() < deadline,
            "no failed connection attempt observed"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(monitor.current(), NowPlaying::Unavailable);

    bus.restart();
    wait_for(&monitor, "ready bus with no players", |s| {
        matches!(s, NowPlaying::Ready { track: None })
    })
    .await;

    // Broken or invalid players must not block healthy ones.
    let _broken = serve_name_only(&bus.address, "org.mpris.MediaPlayer2.broken").await;
    let (invalid, _) = FakePlayer::new("Seeking", "Ignored", &[]);
    let _invalid = serve_player(&bus.address, "org.mpris.MediaPlayer2.invalid", invalid).await;

    // Stopped player is shown when nothing is playing or paused, and loses to paused.
    let (gamma, _) = FakePlayer::new("Stopped", "Stopped song", &["Stopped Artist"]);
    let stopped = serve_player(&bus.address, "org.mpris.MediaPlayer2.gamma", gamma).await;
    wait_for(&monitor, "stopped gamma selected", |s| {
        track_of(s).is_some_and(|t| t.player == "gamma" && t.state == media::PlaybackState::Stopped)
    })
    .await;

    let (alpha, _) = FakePlayer::new("Paused", "Paused song", &["", "Alpha Artist"]);
    let paused = serve_player(&bus.address, "org.mpris.MediaPlayer2.alpha", alpha).await;
    wait_for(&monitor, "paused alpha over stopped gamma", |s| {
        track_of(s).is_some_and(|t| t.player == "alpha" && t.state == media::PlaybackState::Paused)
    })
    .await;
    let paused_track = track_of(&monitor.current()).unwrap().clone();
    assert_eq!(paused_track.artist, "Alpha Artist");

    // A player can vanish after PlaybackStatus succeeds but before Metadata
    // is read. It must not displace a readable fallback with empty metadata.
    let (vanishing_player, vanishing_data) =
        FakePlayer::new("Playing", "Should not publish", &["Vanishing Artist"]);
    let _vanishing = serve_player(
        &bus.address,
        "org.mpris.MediaPlayer2.vanishing",
        vanishing_player,
    )
    .await;
    wait_for(&monitor, "vanishing player selected", |s| {
        track_of(s).is_some_and(|t| t.player == "vanishing")
    })
    .await;
    vanishing_data.lock().unwrap().metadata_read_fails = true;
    wait_for(
        &monitor,
        "healthy fallback after metadata read failure",
        |s| track_of(s).is_some_and(|t| t.player == "alpha" && t.title == "Paused song"),
    )
    .await;

    // Multiple playing sources: beta beats zeta by bus name, and beats paused alpha.
    let (zeta_player, zeta_data) = FakePlayer::new("Playing", "Zeta song", &["Zeta Artist"]);
    {
        let mut zeta = zeta_data.lock().unwrap();
        zeta.album = Some("Night Drive".into());
        zeta.length_us = Some(215_000_000);
        zeta.track_id = Some("/org/mpris/MediaPlayer2/track/1".into());
    }
    let p_zeta = serve_player(&bus.address, "org.mpris.MediaPlayer2.zeta", zeta_player).await;
    let (beta_player, beta_data) = FakePlayer::new(
        "Playing",
        "Hostile\u{202E}\u{1b}[2J Title\n",
        &["Beta\u{7} Artist", "", "Second"],
    );
    let p_beta = serve_player(&bus.address, "org.mpris.MediaPlayer2.beta", beta_player).await;

    wait_for(&monitor, "playing beta selected", |s| {
        track_of(s).is_some_and(|t| t.player == "beta" && t.state == media::PlaybackState::Playing)
    })
    .await;
    let track = track_of(&monitor.current()).cloned().unwrap();
    assert_eq!(track.title, "Hostile[2J Title");
    assert_eq!(track.artist, "Beta Artist, Second");

    // Live state transition and metadata update on existing player connections.
    beta_data.lock().unwrap().status = "Paused".into();
    wait_for(&monitor, "playing zeta after beta pauses", |s| {
        track_of(s).is_some_and(|t| t.player == "zeta" && t.title == "Zeta song")
    })
    .await;

    {
        let mut zeta = zeta_data.lock().unwrap();
        zeta.title = Some("Zeta\tUpdated".into());
        zeta.artist = ArtistField::List(vec!["New Artist".into()]);
    }
    wait_for(&monitor, "zeta metadata updated", |s| {
        track_of(s).is_some_and(|t| {
            t.player == "zeta" && t.title == "Zeta Updated" && t.artist == "New Artist"
        })
    })
    .await;

    // Disappearing players: dropping zeta leaves paused alpha and beta (alpha wins), then none.
    drop(p_zeta);
    wait_for(
        &monitor,
        "paused alpha over paused beta after zeta disappears",
        |s| {
            track_of(s)
                .is_some_and(|t| t.player == "alpha" && t.state == media::PlaybackState::Paused)
        },
    )
    .await;

    drop(p_beta);
    drop(paused);
    drop(stopped);
    wait_for(&monitor, "no active players after all disappear", |s| {
        matches!(s, NowPlaying::Ready { track: None })
    })
    .await;

    // Absent bus: stopping the daemon must surface as unavailable.
    bus.stop();
    wait_for(&monitor, "unavailable after the bus stops", |s| {
        *s == NowPlaying::Unavailable
    })
    .await;

    // Reconnect: restarting the daemon at the same address restores the
    // snapshot without restarting the monitor.
    bus.restart();
    let (alpha_again, alpha_again_data) = FakePlayer::new("Playing", "Back again", &["", "  "]);
    let _alpha = serve_player(&bus.address, "org.mpris.MediaPlayer2.alpha", alpha_again).await;
    wait_for(&monitor, "reconnected alpha", |s| {
        track_of(s).is_some_and(|t| t.player == "alpha" && t.title == "Back again")
    })
    .await;
    let reconnected = track_of(&monitor.current()).unwrap().clone();
    assert_eq!(reconnected.artist, "");

    // Scalar artist and missing metadata fields over D-Bus.
    {
        let mut alpha = alpha_again_data.lock().unwrap();
        alpha.title = None;
        alpha.artist = ArtistField::Scalar("Solo\tArtist".into());
    }
    wait_for(&monitor, "scalar artist with missing title", |s| {
        track_of(s)
            .is_some_and(|t| t.player == "alpha" && t.title.is_empty() && t.artist == "Solo Artist")
    })
    .await;

    {
        let mut alpha = alpha_again_data.lock().unwrap();
        alpha.artist = ArtistField::Missing;
        alpha.title = Some("Back again".into());
    }
    wait_for(&monitor, "missing artist restores Back again", |s| {
        track_of(s)
            .is_some_and(|t| t.player == "alpha" && t.title == "Back again" && t.artist.is_empty())
    })
    .await;

    // App integration: App::open exposes the same MPRIS snapshot through now_playing().
    let app_dir = tempfile::tempdir().unwrap();
    let app = App::open_with_media(app_dir.path(), Monitor::start_at(&bus.address))
        .await
        .unwrap();
    wait_for_app(&app, "app reads reconnected alpha", |s| {
        track_of(s).is_some_and(|t| t.player == "alpha" && t.title == "Back again")
    })
    .await;
    app.shutdown().await.unwrap();
    drop(app);

    assert_no_player_method_calls();
    monitor.stop();
    drop(monitor);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mpris_concurrent_player_reads_are_capped_at_eight() {
    let dir = tempfile::tempdir().unwrap();
    let mut bus = PrivateBus::pending(dir.path());
    bus.restart();

    let in_flight = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let mut connections = Vec::new();
    for index in 0..20 {
        let player = GatedPlayer {
            status: "Paused",
            hold: Duration::from_millis(500),
            stall: false,
            in_flight: Arc::clone(&in_flight),
            peak: Arc::clone(&peak),
        };
        let name = format!("org.mpris.MediaPlayer2.gate{index:02}");
        connections.push(serve_gated(&bus.address, &name, player).await);
    }

    let monitor = Monitor::start_at(&bus.address);
    let deadline = Instant::now() + WAIT;
    while peak.load(Ordering::SeqCst) < MAX_CONCURRENT_READS {
        assert!(
            Instant::now() < deadline,
            "no concurrent player reads observed"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // Let all 20 players be read in three batches of at most eight.
    wait_for(&monitor, "all gated players read", |s| {
        track_of(s).is_some_and(|t| t.player == "gate00")
    })
    .await;
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert_eq!(
        peak.load(Ordering::SeqCst),
        MAX_CONCURRENT_READS,
        "player reads must be capped at {MAX_CONCURRENT_READS} in flight"
    );
    monitor.stop();
    drop(connections);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mpris_stalled_player_read_times_out_while_scan_proceeds() {
    let dir = tempfile::tempdir().unwrap();
    let mut bus = PrivateBus::pending(dir.path());
    bus.restart();

    let in_flight = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let stalled = GatedPlayer {
        status: "Playing",
        hold: Duration::ZERO,
        stall: true,
        in_flight: Arc::clone(&in_flight),
        peak: Arc::clone(&peak),
    };
    let _stalled = serve_gated(&bus.address, "org.mpris.MediaPlayer2.stalled", stalled).await;
    let healthy = GatedPlayer {
        status: "Paused",
        hold: Duration::ZERO,
        stall: false,
        in_flight: Arc::clone(&in_flight),
        peak: Arc::clone(&peak),
    };
    let _healthy = serve_gated(&bus.address, "org.mpris.MediaPlayer2.healthy", healthy).await;

    // The stalled read sorts into the same batch as the healthy player. Only
    // the per-read timeout lets the healthy player be published.
    let monitor = Monitor::start_at(&bus.address);
    wait_for(
        &monitor,
        "healthy player published while a read is stalled",
        |s| {
            track_of(s)
                .is_some_and(|t| t.player == "healthy" && t.state == media::PlaybackState::Paused)
        },
    )
    .await;
    monitor.stop();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mpris_bus_disconnect_during_property_read_reports_unavailable() {
    let dir = tempfile::tempdir().unwrap();
    let mut bus = PrivateBus::pending(dir.path());
    bus.restart();

    let in_flight = Arc::new(AtomicUsize::new(0));
    let stalled = GatedPlayer {
        status: "Playing",
        hold: Duration::ZERO,
        stall: true,
        in_flight: Arc::clone(&in_flight),
        peak: Arc::new(AtomicUsize::new(0)),
    };
    let _stalled = serve_gated(&bus.address, "org.mpris.MediaPlayer2.stalled", stalled).await;

    let monitor = Monitor::start_at(&bus.address);
    let deadline = Instant::now() + WAIT;
    while in_flight.load(Ordering::SeqCst) == 0 {
        assert!(Instant::now() < deadline, "the property read never started");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    // The daemon dies while PlaybackStatus is in flight. The read must fail as
    // a transport error, not as one skipped player that leaves Ready behind.
    let stopped = Instant::now();
    bus.stop();
    // Sample for longer than the 2 s per-read timeout. Unavailable must appear
    // within a second of the disconnect, and Ready must never follow it.
    let sampling_until = stopped + Duration::from_secs(3);
    let mut unavailable_at = None;
    while Instant::now() < sampling_until {
        match monitor.current() {
            NowPlaying::Unavailable => {
                unavailable_at.get_or_insert(Instant::now());
            }
            ready @ NowPlaying::Ready { .. } => {
                assert!(
                    unavailable_at.is_none(),
                    "published {ready:?} after the bus disconnected"
                );
            }
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let unavailable_at = unavailable_at.expect("a disconnect mid-read must publish unavailable");
    assert!(
        unavailable_at.duration_since(stopped) < Duration::from_secs(1),
        "unavailable published too late: {:?}",
        unavailable_at.duration_since(stopped)
    );
    monitor.stop();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mpris_reconnect_backoff_grows_on_repeated_failures_and_resets_after_recovery() {
    let dir = tempfile::tempdir().unwrap();
    let mut bus = PrivateBus::pending(dir.path());

    // Absent bus: each failed connection attempt is timestamped.
    let monitor = Monitor::start_at(&bus.address);
    let mut attempts: Vec<Instant> = Vec::new();
    let mut seen = 0;
    let deadline = Instant::now() + WAIT;
    while attempts.len() < 4 {
        let failed = monitor.failed_connections();
        while seen < failed {
            attempts.push(Instant::now());
            seen += 1;
        }
        assert!(
            Instant::now() < deadline,
            "too few failed connection attempts"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    // Expected gaps near 2s, 4s, 8s. Constant-rate retries would stay flat.
    let gaps: Vec<Duration> = attempts.windows(2).map(|w| w[1] - w[0]).collect();
    assert!(
        gaps[1] >= gaps[0] + Duration::from_millis(1500),
        "second retry gap {:?} did not grow from {:?}",
        gaps[1],
        gaps[0]
    );
    assert!(
        gaps[2] >= gaps[1] + Duration::from_millis(3000),
        "third retry gap {:?} did not grow from {:?}",
        gaps[2],
        gaps[1]
    );

    // Recovery resets the backoff. A later outage must retry after the
    // minimum delay, not the delay the previous outage had reached.
    bus.restart();
    wait_for(&monitor, "ready after recovery", |s| {
        matches!(s, NowPlaying::Ready { track: None })
    })
    .await;
    let before = monitor.failed_connections();
    bus.stop();
    let stopped_at = Instant::now();
    let deadline = Instant::now() + WAIT;
    while monitor.failed_connections() == before {
        assert!(
            Instant::now() < deadline,
            "no retry after the second outage"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let retry_after = stopped_at.elapsed();
    assert!(
        retry_after < Duration::from_secs(10),
        "backoff did not reset after recovery: retried after {retry_after:?}"
    );
    monitor.stop();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mpris_monitor_is_read_only_and_never_calls_player_methods() {
    let dir = tempfile::tempdir().unwrap();
    let mut bus = PrivateBus::pending(dir.path());
    bus.restart();

    let (playing, _) = FakePlayer::new("Playing", "Read only", &["Artist"]);
    let _player = serve_player(&bus.address, "org.mpris.MediaPlayer2.readonly", playing).await;
    let monitor = Monitor::start_at(&bus.address);
    wait_for(&monitor, "playing track read", |s| {
        track_of(s).is_some_and(|t| t.player == "readonly")
    })
    .await;
    // Several poll cycles pass after the first read. Any playback call would
    // already be recorded by the fake.
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_no_player_method_calls();
    monitor.stop();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mpris_wrong_typed_players_are_skipped_without_blocking_healthy_player() {
    let dir = tempfile::tempdir().unwrap();
    let mut bus = PrivateBus::pending(dir.path());
    bus.restart();

    // Wrong-typed replies are per-player failures, not bus failures. Both
    // broken players claim Playing, so a healthy Paused player is shown only
    // if they are skipped.
    let _bad_status = Builder::address(bus.address.as_str())
        .name("org.mpris.MediaPlayer2.badstatus")
        .serve_at(OBJECT_PATH, WrongStatusPlayer)
        .build()
        .await
        .expect("connect wrong-typed status player");
    let _bad_metadata = Builder::address(bus.address.as_str())
        .name("org.mpris.MediaPlayer2.badmeta")
        .serve_at(OBJECT_PATH, WrongMetadataPlayer)
        .build()
        .await
        .expect("connect wrong-typed metadata player");
    let (healthy, _) = FakePlayer::new("Paused", "Healthy song", &["Healthy Artist"]);
    let _healthy = serve_player(&bus.address, "org.mpris.MediaPlayer2.healthy", healthy).await;

    let monitor = Monitor::start_at(&bus.address);
    wait_for(&monitor, "healthy track beside wrong-typed players", |s| {
        track_of(s).is_some_and(|t| t.player == "healthy" && t.title == "Healthy song")
    })
    .await;
    // Stays Ready across further polls; a poll failure would publish unavailable.
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(
        track_of(&monitor.current()).is_some_and(|t| t.player == "healthy"),
        "healthy player lost after more polls: {:?}",
        monitor.current()
    );
    monitor.stop();
}
