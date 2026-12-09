//! Read-only MPRIS now-playing monitor.
//!
//! The monitor reads `PlaybackStatus` and `Metadata` from a rotating window
//! of `org.mpris.MediaPlayer2.*` names on the session bus and publishes the
//! highest-ranked cached snapshot. It never sends playback commands. An
//! absent or failing bus is reported as unavailable and retried with bounded
//! backoff.

use anyhow::Context;
use serde::Serialize;
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{
    sync::watch,
    task::{JoinHandle, JoinSet},
    time::timeout,
};
use zbus::{Connection, OwnedVariant, Proxy, Variant, fdo::DBusProxy};

const PREFIX: &str = "org.mpris.MediaPlayer2.";
const OBJECT_PATH: &str = "/org/mpris/MediaPlayer2";
const PLAYER_INTERFACE: &str = "org.mpris.MediaPlayer2.Player";
const MAX_TEXT_CHARS: usize = 200;
// Bound CPU spent scanning hostile strings even when they contain only
// characters that sanitization removes.
const MAX_TEXT_INPUT_CHARS: usize = 4_096;
const MAX_ARTISTS_PROCESSED: usize = 64;
// A reply with more metadata keys than this is rejected as hostile.
const MAX_METADATA_ENTRIES: usize = 256;
const MAX_PLAYERS_PER_POLL: usize = 64;
const MAX_CONCURRENT_PLAYER_READS: usize = 8;
const POLL_INTERVAL: Duration = Duration::from_secs(2);
const MIN_RETRY: Duration = Duration::from_secs(2);
const MAX_RETRY: Duration = Duration::from_secs(60);
const BUS_TIMEOUT: Duration = Duration::from_secs(5);
const PLAYER_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PlaybackState {
    Playing,
    Paused,
    Stopped,
}

impl PlaybackState {
    /// Parses the MPRIS `PlaybackStatus` string. Unknown values are not playable.
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "Playing" => Some(Self::Playing),
            "Paused" => Some(Self::Paused),
            "Stopped" => Some(Self::Stopped),
            _ => None,
        }
    }
}

/// One MPRIS player that was readable on its latest scan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlayerSnapshot {
    pub bus_name: String,
    pub title: String,
    pub artist: String,
    /// Sanitized and bounded like the other text fields. Not part of `Track`.
    pub album: String,
    pub state: PlaybackState,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Track {
    pub player: String,
    pub title: String,
    pub artist: String,
    pub state: PlaybackState,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum NowPlaying {
    /// The session bus could not be read.
    #[default]
    Unavailable,
    /// The bus is readable. `track` is `None` when no player exposes state.
    Ready { track: Option<Track> },
}

/// Removes control, bidirectional-override, and invisible format characters,
/// collapses whitespace, and bounds the length in characters.
pub fn sanitize_text(value: &str) -> String {
    let mut out = String::new();
    let mut count = 0;
    let mut pending_space = false;
    for c in value.chars().take(MAX_TEXT_INPUT_CHARS) {
        if c.is_whitespace() {
            if count > 0 {
                pending_space = true;
            }
            continue;
        }
        if c.is_control() || is_ignored_format(c) {
            continue;
        }
        if pending_space {
            if count + 1 >= MAX_TEXT_CHARS {
                break;
            }
            out.push(' ');
            count += 1;
            pending_space = false;
        }
        if count == MAX_TEXT_CHARS {
            break;
        }
        out.push(c);
        count += 1;
    }
    out
}

fn is_ignored_format(c: char) -> bool {
    is_bidi_control(c) || matches!(c, '\u{200B}' | '\u{FEFF}')
}

fn is_bidi_control(c: char) -> bool {
    matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
        || matches!(c, '\u{061C}' | '\u{200E}' | '\u{200F}')
}

/// Returns the short player name from an MPRIS bus name.
pub fn player_label(bus_name: &str) -> String {
    let suffix = bus_name.strip_prefix(PREFIX).unwrap_or(bus_name);
    sanitize_text(suffix)
}

/// Chooses the player to show: playing players first, then paused and
/// stopped, with ties broken by ascending bus name.
pub fn select(players: &[PlayerSnapshot]) -> Option<&PlayerSnapshot> {
    select_player(players.iter())
}

fn select_player<'a>(
    players: impl Iterator<Item = &'a PlayerSnapshot>,
) -> Option<&'a PlayerSnapshot> {
    players.min_by(|a, b| {
        rank(a.state)
            .cmp(&rank(b.state))
            .then_with(|| a.bus_name.cmp(&b.bus_name))
    })
}

fn rank(state: PlaybackState) -> u8 {
    match state {
        PlaybackState::Playing => 0,
        PlaybackState::Paused => 1,
        PlaybackState::Stopped => 2,
    }
}

/// Builds the public snapshot from the readable players.
pub fn summarize(players: &[PlayerSnapshot]) -> NowPlaying {
    summarize_player(select(players))
}

fn summarize_player(player: Option<&PlayerSnapshot>) -> NowPlaying {
    let track = player.map(|player| Track {
        player: player_label(&player.bus_name),
        title: sanitize_text(&player.title),
        artist: sanitize_text(&player.artist),
        state: player.state,
    });
    NowPlaying::Ready { track }
}

/// Doubles the retry delay after each failure, bounded by `MAX_RETRY`.
pub fn next_retry(current: Option<Duration>) -> Duration {
    match current {
        None => MIN_RETRY,
        Some(delay) => (delay * 2).min(MAX_RETRY),
    }
}

/// Owns the background poller. Dropping the monitor stops polling.
pub struct Monitor {
    snapshot: watch::Receiver<NowPlaying>,
    failed_connections: Arc<AtomicUsize>,
    task: JoinHandle<()>,
}

impl Monitor {
    /// Starts polling the session bus. Must run inside a Tokio runtime.
    pub fn start() -> Self {
        Self::spawn(None)
    }

    /// Starts polling the bus at an explicit D-Bus address instead of the
    /// session bus, without reading or changing the process environment.
    pub fn start_at(address: &str) -> Self {
        Self::spawn(Some(address.to_owned()))
    }

    fn spawn(address: Option<String>) -> Self {
        let (sender, snapshot) = watch::channel(NowPlaying::default());
        let failed_connections = Arc::new(AtomicUsize::new(0));
        let task = tokio::spawn(poll(sender, address, Arc::clone(&failed_connections)));
        Self {
            snapshot,
            failed_connections,
            task,
        }
    }

    /// Number of bus connection attempts that have failed so far.
    pub fn failed_connections(&self) -> usize {
        self.failed_connections.load(Ordering::Acquire)
    }

    pub fn current(&self) -> NowPlaying {
        self.snapshot.borrow().clone()
    }

    /// Stops background polling. Dropping the monitor also stops polling.
    pub fn stop(&self) {
        self.task.abort();
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn poll(
    sender: watch::Sender<NowPlaying>,
    address: Option<String>,
    failed_connections: Arc<AtomicUsize>,
) {
    let mut connection: Option<Connection> = None;
    let mut retry: Option<Duration> = None;
    let mut scan = PlayerScan::default();
    loop {
        let (snapshot, delay) = match connection.take() {
            Some(conn) => match read_players(&conn, &mut scan).await {
                Ok(()) => {
                    connection = Some(conn);
                    retry = None;
                    (scan.snapshot(), POLL_INTERVAL)
                }
                Err(error) => {
                    // Reset the scan along with the failed connection.
                    scan = PlayerScan::default();
                    tracing::warn!(%error, "Read MPRIS players");
                    let delay = next_retry(retry);
                    retry = Some(delay);
                    (NowPlaying::Unavailable, delay)
                }
            },
            None => match connect(address.as_deref()).await {
                Ok(conn) => {
                    connection = Some(conn);
                    continue;
                }
                Err(error) => {
                    tracing::debug!(%error, "Connect to session bus for MPRIS");
                    failed_connections.fetch_add(1, Ordering::AcqRel);
                    let delay = next_retry(retry);
                    retry = Some(delay);
                    (NowPlaying::Unavailable, delay)
                }
            },
        };
        if sender.send(snapshot).is_err() {
            return;
        }
        tokio::time::sleep(delay).await;
    }
}

async fn connect(address: Option<&str>) -> anyhow::Result<Connection> {
    let connection = async {
        match address {
            Some(address) => zbus::connection::Builder::address(address).build().await,
            None => Connection::session().await,
        }
    };
    let Ok(result) = timeout(BUS_TIMEOUT, connection).await else {
        anyhow::bail!("Timed out connecting to session bus");
    };
    result.context("Connect to session bus")
}

async fn list_mpris_names(conn: &Connection) -> zbus::Result<Vec<String>> {
    let names = DBusProxy::new(conn).await?.list_names().await?;
    Ok(sorted_mpris_names(
        names.into_iter().map(|name| name.to_string()),
    ))
}

fn sorted_mpris_names(names: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut players: Vec<_> = names
        .into_iter()
        .filter(|name| {
            name.strip_prefix(PREFIX)
                .is_some_and(|suffix| !suffix.is_empty())
        })
        .collect();
    players.sort();
    players
}

#[derive(Default)]
struct PlayerScan {
    /// Last name read in the previous window. The next window resumes after
    /// it, so a name that appears or disappears elsewhere in the sorted list
    /// cannot shift the cursor across the window boundary.
    cursor: Option<String>,
    snapshots: HashMap<String, PlayerSnapshot>,
}

impl PlayerScan {
    fn begin_poll<'a>(&mut self, names: &'a [String]) -> Vec<&'a str> {
        self.snapshots
            .retain(|name, _| names.binary_search(name).is_ok());
        if names.is_empty() {
            self.cursor = None;
            return Vec::new();
        }

        let start = match &self.cursor {
            Some(last) => names.partition_point(|name| name.as_str() <= last.as_str()),
            None => 0,
        } % names.len();
        let count = names.len().min(MAX_PLAYERS_PER_POLL);
        let window: Vec<_> = names[start..]
            .iter()
            .chain(&names[..start])
            .take(count)
            .map(String::as_str)
            .collect();
        self.cursor = window.last().map(|name| (*name).to_owned());
        // A failed refresh must not leave an older snapshot in contention.
        for name in &window {
            self.snapshots.remove(*name);
        }
        window
    }

    fn record(&mut self, player: PlayerSnapshot) {
        self.snapshots.insert(player.bus_name.clone(), player);
    }

    fn snapshot(&self) -> NowPlaying {
        summarize_player(select_player(self.snapshots.values()))
    }
}

async fn read_players(conn: &Connection, scan: &mut PlayerScan) -> anyhow::Result<()> {
    let Ok(listed) = timeout(BUS_TIMEOUT, list_mpris_names(conn)).await else {
        anyhow::bail!("Timed out listing session bus names");
    };
    let names = listed.context("List session bus names")?;
    let window = scan.begin_poll(&names);
    let mut reads = JoinSet::new();
    for batch in window.chunks(MAX_CONCURRENT_PLAYER_READS) {
        for &bus_name in batch {
            let conn = conn.clone();
            let bus_name = bus_name.to_owned();
            reads.spawn(async move {
                let result = timeout(PLAYER_TIMEOUT, read_player(&conn, &bus_name)).await;
                (bus_name, result)
            });
        }
        while let Some(joined) = reads.join_next().await {
            match joined {
                Ok((_, Ok(Ok(Some(player))))) => scan.record(player),
                Ok((_, Ok(Ok(None)))) => {}
                // A transport failure means the bus is gone, not that one
                // player is. Fail the poll so the caller reports unavailable.
                Ok((_, Ok(Err(error)))) => return Err(error).context("Read MPRIS player"),
                Ok((bus_name, Err(_))) => {
                    tracing::debug!(%bus_name, "Timed out reading MPRIS player");
                }
                Err(error) => {
                    tracing::debug!(%error, "MPRIS player read task ended");
                }
            }
        }
    }
    Ok(())
}

/// Reads one player. `Ok(None)` means the player is gone or unreadable. `Err`
/// means the bus connection failed, which is not a per-player condition.
async fn read_player(conn: &Connection, bus_name: &str) -> zbus::Result<Option<PlayerSnapshot>> {
    let proxy = match Proxy::new(conn, bus_name, OBJECT_PATH, PLAYER_INTERFACE).await {
        Ok(proxy) => proxy,
        Err(error) => return player_gone(conn, error),
    };
    // A player can disappear between listing and reading; skip it.
    let status = match proxy.get_property::<String>("PlaybackStatus").await {
        Ok(status) => status,
        Err(error) => return player_gone(conn, error),
    };
    let Some(state) = PlaybackState::parse(&status) else {
        return Ok(None);
    };
    // A failed property read means the player disappeared or is unreadable;
    // only missing fields within a successfully read map use empty fallbacks.
    let metadata: HashMap<String, OwnedVariant> = match proxy.get_property("Metadata").await {
        Ok(metadata) => metadata,
        Err(error) => return player_gone(conn, error),
    };
    Ok(snapshot_from_metadata(bus_name, state, &metadata))
}

/// Builds a player snapshot from a decoded `Metadata` map. zbus has already
/// decoded the whole reply, so the key-count limit is applied before any
/// per-field work. An oversized reply yields no snapshot.
fn snapshot_from_metadata(
    bus_name: &str,
    state: PlaybackState,
    metadata: &HashMap<String, OwnedVariant>,
) -> Option<PlayerSnapshot> {
    if metadata.len() > MAX_METADATA_ENTRIES {
        tracing::debug!(%bus_name, "Ignored MPRIS player with oversized metadata");
        return None;
    }
    let (title, artist) = metadata_text(metadata);
    Some(PlayerSnapshot {
        bus_name: bus_name.to_owned(),
        title,
        artist,
        album: metadata_album(metadata),
        state,
    })
}

/// Only a closed connection or a connection-level I/O failure is a transport
/// failure. Any other error on one name, including a wrong-typed reply from a
/// broken or hostile player, skips that player and keeps the bus healthy.
fn player_gone(conn: &Connection, error: zbus::Error) -> zbus::Result<Option<PlayerSnapshot>> {
    if conn.is_closed()
        || matches!(
            error,
            zbus::Error::InputOutput(_) | zbus::Error::Connection(..) | zbus::Error::Handshake(_)
        )
    {
        return Err(error);
    }
    tracing::debug!(%error, "Skipped unreadable MPRIS player");
    Ok(None)
}

fn metadata_album(metadata: &HashMap<String, OwnedVariant>) -> String {
    match metadata.get("xesam:album").map(|value| &**value) {
        Some(Variant::Str(album)) => sanitize_text(album),
        _ => String::new(),
    }
}

fn metadata_text(metadata: &HashMap<String, OwnedVariant>) -> (String, String) {
    let title = metadata
        .get("xesam:title")
        .and_then(|value| match &**value {
            // Borrow the untrusted string; sanitize_text bounds how much is read.
            Variant::Str(title) => Some(sanitize_text(title)),
            _ => None,
        })
        .unwrap_or_default();
    let artist = metadata.get("xesam:artist").map(artist_text);
    (title, artist.unwrap_or_default())
}

/// Borrows at most `MAX_ARTISTS_PROCESSED` string elements from an untrusted
/// `xesam:artist` value without cloning or converting the whole array.
fn artist_names(value: &OwnedVariant) -> impl Iterator<Item = &str> {
    let elements: &[Variant<'static>] = match &**value {
        Variant::Array(array) => array.inner(),
        _ => &[],
    };
    elements
        .iter()
        .take(MAX_ARTISTS_PROCESSED)
        .filter_map(|element| match element {
            Variant::Str(name) => Some(&**name),
            _ => None,
        })
}

fn artist_text(value: &OwnedVariant) -> String {
    if let Variant::Str(name) = &**value {
        return sanitize_text(name);
    }
    let mut joined = String::new();
    for name in artist_names(value) {
        let clean = sanitize_text(name);
        if clean.is_empty() {
            continue;
        }
        if !joined.is_empty() {
            joined.push_str(", ");
        }
        joined.push_str(&clean);
        if joined.chars().count() >= MAX_TEXT_CHARS {
            break;
        }
    }
    sanitize_text(&joined)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn player(bus: &str, state: PlaybackState) -> PlayerSnapshot {
        PlayerSnapshot {
            bus_name: format!("{PREFIX}{bus}"),
            title: format!("{bus} title"),
            artist: "artist".into(),
            album: String::new(),
            state,
        }
    }

    fn scan_names(count: usize) -> Vec<String> {
        (0..count).map(|i| format!("{PREFIX}p{i:03}")).collect()
    }

    #[test]
    fn rotating_scan_covers_every_name_within_the_poll_bound() {
        for count in [65_usize, 128, 129] {
            let names = scan_names(count);
            let mut scan = PlayerScan::default();
            let mut expected = names.iter().map(String::as_str).cycle();
            let polls_per_rotation = count.div_ceil(64);
            for _ in 0..2 * polls_per_rotation {
                let window = scan.begin_poll(&names);
                assert_eq!(window.len(), 64);
                assert!(window.into_iter().eq(expected.by_ref().take(64)));
            }
        }
    }

    #[test]
    fn late_playing_player_wins_and_stays_selected_between_reads() {
        let names = scan_names(128);
        let mut scan = PlayerScan::default();
        for winner in ["p000", "p127", "p127"] {
            for name in scan.begin_poll(&names) {
                let suffix = name.strip_prefix(PREFIX).unwrap();
                let state = if suffix == "p127" {
                    PlaybackState::Playing
                } else {
                    PlaybackState::Paused
                };
                scan.record(player(suffix, state));
            }
            let NowPlaying::Ready { track: Some(track) } = scan.snapshot() else {
                panic!("expected a track");
            };
            assert_eq!(track.player, winner);
        }
    }

    #[test]
    fn rotating_scan_drops_disappeared_players_outside_the_window() {
        let mut names = scan_names(129);
        let mut scan = PlayerScan::default();
        scan.begin_poll(&names);
        let disappeared = player("p000", PlaybackState::Playing);
        let fallback = player("p001", PlaybackState::Paused);
        scan.record(disappeared.clone());
        scan.record(fallback.clone());
        assert_eq!(scan.snapshot(), summarize(&[disappeared]));

        names.remove(0);
        let window = scan.begin_poll(&names);
        assert!(!window.contains(&fallback.bus_name.as_str()));
        assert_eq!(scan.snapshot(), summarize(&[fallback]));
    }

    #[test]
    fn rotating_scan_drops_previous_snapshot_when_refresh_fails() {
        let names = scan_names(1);
        let mut scan = PlayerScan::default();
        let playing = player("p000", PlaybackState::Playing);
        scan.begin_poll(&names);
        scan.record(playing.clone());
        assert_eq!(scan.snapshot(), summarize(&[playing]));

        assert_eq!(scan.begin_poll(&names), [names[0].as_str()]);
        // A failed read supplies no snapshot for the name in this window.
        assert_eq!(scan.snapshot(), NowPlaying::Ready { track: None });
    }

    #[test]
    fn prefers_playing_over_paused_and_breaks_ties_by_bus_name() {
        let players = [
            player("zeta", PlaybackState::Playing),
            player("alpha", PlaybackState::Paused),
            player("beta", PlaybackState::Playing),
        ];
        assert_eq!(select(&players).unwrap().bus_name, format!("{PREFIX}beta"));
        let paused = [
            player("zeta", PlaybackState::Paused),
            player("alpha", PlaybackState::Paused),
        ];
        assert_eq!(select(&paused).unwrap().bus_name, format!("{PREFIX}alpha"));
        assert!(select(&[]).is_none());
    }

    #[test]
    fn mpris_name_listing_does_not_exclude_late_alphabetical_players() {
        let names = (0..64)
            .map(|index| format!("{PREFIX}player-{index:02}"))
            .chain([format!("{PREFIX}zz-last"), "org.example.Other".into()]);
        let listed = sorted_mpris_names(names);
        assert_eq!(listed.len(), 65);
        assert!(
            listed
                .iter()
                .any(|name| name == &format!("{PREFIX}zz-last"))
        );
    }

    #[test]
    fn disappearing_player_is_absent_from_the_summary() {
        let before = summarize(&[player("one", PlaybackState::Playing)]);
        let after = summarize(&[]);
        assert!(matches!(before, NowPlaying::Ready { track: Some(_) }));
        assert_eq!(after, NowPlaying::Ready { track: None });
    }

    #[test]
    fn sanitizes_control_bidi_whitespace_and_length() {
        assert_eq!(sanitize_text("a\u{0007}b\u{202E}c\n\td"), "abc d");
        assert_eq!(sanitize_text("  Song \t\r\n Name  "), "Song Name");
        assert_eq!(sanitize_text("x\u{202E}\u{2066}y"), "xy");
        assert_eq!(sanitize_text("Line1\nLine2"), "Line1 Line2");
        let long = "é".repeat(500);
        assert_eq!(sanitize_text(&long).chars().count(), MAX_TEXT_CHARS);
    }

    #[test]
    fn summarize_preserves_player_with_empty_metadata() {
        let mut bare = player("elisa", PlaybackState::Paused);
        bare.title.clear();
        bare.artist.clear();
        let NowPlaying::Ready { track: Some(track) } = summarize(&[bare]) else {
            panic!("expected a track");
        };
        assert_eq!(track.player, "elisa");
        assert_eq!(track.title, "");
        assert_eq!(track.artist, "");
        assert_eq!(track.state, PlaybackState::Paused);
    }

    #[test]
    fn summary_sanitizes_metadata_and_labels_player() {
        let mut hostile = player("vlc", PlaybackState::Playing);
        hostile.title = "Bad\u{1b}[2J\u{202E}Title\n".into();
        hostile.artist = "Artist\u{0}".into();
        let NowPlaying::Ready { track: Some(track) } = summarize(&[hostile]) else {
            panic!("expected a track");
        };
        assert_eq!(track.player, "vlc");
        assert_eq!(track.title, "Bad[2JTitle");
        assert_eq!(track.artist, "Artist");
        assert_eq!(track.state, PlaybackState::Playing);
    }

    #[test]
    fn prefers_paused_over_stopped_and_breaks_stopped_ties() {
        let players = [
            player("zeta", PlaybackState::Stopped),
            player("alpha", PlaybackState::Stopped),
            player("beta", PlaybackState::Paused),
        ];
        assert_eq!(select(&players).unwrap().bus_name, format!("{PREFIX}beta"));
        let stopped = [
            player("zeta", PlaybackState::Stopped),
            player("alpha", PlaybackState::Stopped),
        ];
        let expected = format!("{PREFIX}alpha");
        assert_eq!(select(&stopped).unwrap().bus_name, expected);
    }

    #[test]
    fn player_label_strips_prefix_and_sanitizes_suffix() {
        let raw = format!("{PREFIX}bad\u{202E}\nplayer");
        assert_eq!(player_label(&raw), "bad player");
        let firefox = format!("{PREFIX}firefox.instance_1_105");
        assert_eq!(player_label(&firefox), "firefox.instance_1_105");
    }

    #[test]
    fn sanitizes_bidi_marks_invisible_chars_and_trimmed_truncation() {
        let clean = sanitize_text("a\u{061C}\u{200E}\u{200F}\u{200B}\u{FEFF}b");
        assert_eq!(clean, "ab");
        let boundary = format!("{} tail", "a".repeat(MAX_TEXT_CHARS - 1));
        assert_eq!(sanitize_text(&boundary), "a".repeat(MAX_TEXT_CHARS - 1));
    }

    fn str_var(value: &str) -> OwnedVariant {
        let variant = zbus::Variant::from(value.to_owned());
        OwnedVariant::try_from(variant).unwrap()
    }

    fn list_var(values: &[&str]) -> OwnedVariant {
        let items: Vec<String> = values.iter().map(|s| (*s).to_owned()).collect();
        let variant = zbus::Variant::from(items);
        OwnedVariant::try_from(variant).unwrap()
    }

    #[test]
    fn metadata_text_filters_empty_artists_and_accepts_scalar_artist() {
        let mut map = HashMap::new();
        let title = str_var("  Song\u{200E}\nTitle  ");
        map.insert("xesam:title".to_owned(), title);
        let artists = list_var(&["", "  \u{202E}", "Alpha", "Beta\n"]);
        map.insert("xesam:artist".to_owned(), artists);
        let expected = ("Song Title".to_owned(), "Alpha, Beta".to_owned());
        assert_eq!(metadata_text(&map), expected);

        let mut empty_artists = HashMap::new();
        empty_artists.insert("xesam:artist".to_owned(), list_var(&["", "  "]));
        let empty = (String::new(), String::new());
        assert_eq!(metadata_text(&empty_artists), empty);

        let mut scalar = HashMap::new();
        scalar.insert("xesam:artist".to_owned(), str_var("Solo\tArtist"));
        scalar.insert("xesam:title".to_owned(), list_var(&["not-a-scalar"]));
        let expected = (String::new(), "Solo Artist".to_owned());
        assert_eq!(metadata_text(&scalar), expected);
        assert_eq!(metadata_text(&HashMap::new()), empty);
    }

    #[test]
    fn bounds_oversized_text_and_artist_arrays() {
        let huge = "word \u{200B}".repeat(5_000);
        let sanitized = sanitize_text(&huge);
        assert!(sanitized.chars().count() <= MAX_TEXT_CHARS);
        assert!(!sanitized.ends_with(' '));

        let head = "a".repeat(MAX_TEXT_CHARS - 2);
        let mut trailing = HashMap::new();
        trailing.insert("xesam:artist".to_owned(), list_var(&[&head, "tail"]));
        let (_, artist) = metadata_text(&trailing);
        assert_eq!(artist, format!("{head},"));

        let many = vec!["1234567"; 100];
        let mut bounded = HashMap::new();
        bounded.insert("xesam:artist".to_owned(), list_var(&many));
        let (_, artist) = metadata_text(&bounded);
        assert_eq!(artist.chars().count(), MAX_TEXT_CHARS);
        assert!(artist.ends_with(", 12"));
    }

    #[test]
    fn large_blank_artist_list_has_bounded_processing_and_output() {
        let mut blanks = vec![String::new(); 100_000];
        blanks.push("must not be visited".into());
        let value = OwnedVariant::try_from(zbus::Variant::from(blanks)).unwrap();
        // The artist walker deliberately stops after MAX_ARTISTS_PROCESSED;
        // a valid value after that boundary is not visited or emitted.
        let (_, artist) = metadata_text(&HashMap::from([("xesam:artist".into(), value)]));
        assert!(artist.is_empty());
        // Conversion cost is bounded: the walker borrows at most MAX_ARTISTS_PROCESSED elements.
        let large = OwnedVariant::try_from(zbus::Variant::from(vec!["artist"; 100_000])).unwrap();
        assert_eq!(artist_names(&large).count(), MAX_ARTISTS_PROCESSED);
        let numbers = OwnedVariant::try_from(zbus::Variant::from(vec![7_u32; 10])).unwrap();
        assert_eq!(artist_names(&numbers).count(), 0);
        assert!(artist_text(&numbers).is_empty());

        let hostile = "\u{200B}".repeat(MAX_TEXT_INPUT_CHARS * 2);
        assert!(sanitize_text(&hostile).is_empty());
    }

    #[test]
    fn parses_only_known_playback_states() {
        assert_eq!(
            PlaybackState::parse("Playing"),
            Some(PlaybackState::Playing)
        );
        assert_eq!(PlaybackState::parse("Paused"), Some(PlaybackState::Paused));
        assert_eq!(
            PlaybackState::parse("Stopped"),
            Some(PlaybackState::Stopped)
        );
        assert_eq!(PlaybackState::parse("Seeking"), None);
    }

    #[test]
    fn backoff_starts_small_and_is_bounded() {
        let mut delay = None;
        let mut seen = Vec::new();
        for _ in 0..8 {
            let next = next_retry(delay);
            seen.push(next);
            delay = Some(next);
        }
        assert_eq!(seen[0], MIN_RETRY);
        assert_eq!(seen[1], MIN_RETRY * 2);
        assert!(seen.iter().all(|d| *d <= MAX_RETRY));
        assert_eq!(*seen.last().unwrap(), MAX_RETRY);
    }

    /// A name set that keeps 65 persistent players and churns transient names
    /// before, inside and after the cursor. Every persistent name must still be
    /// read at least once in any two consecutive polls.
    #[test]
    fn rotating_scan_resumes_after_last_name_across_65_name_shifts() {
        use std::collections::BTreeSet;
        let mut seed = 0x2545_F491_4F6C_DD1D_u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let persistent: Vec<String> = (0..65).map(|i| format!("{PREFIX}p{i:03}")).collect();
        let mut names: BTreeSet<String> = persistent.iter().cloned().collect();
        let mut transient: Vec<String> = Vec::new();
        let mut scan = PlayerScan::default();
        let mut last_read: HashMap<String, usize> = HashMap::new();
        for poll in 0..400 {
            match next() % 4 {
                0 if names.len() < 128 => {
                    let letter = char::from(b'a' + (next() % 26) as u8);
                    let name = format!("{PREFIX}{letter}{:04}", next() % 10_000);
                    if names.insert(name.clone()) {
                        transient.push(name);
                    }
                }
                1 if !transient.is_empty() => {
                    let index = (next() % transient.len() as u64) as usize;
                    names.remove(&transient.swap_remove(index));
                }
                _ => {}
            }
            let sorted: Vec<String> = names.iter().cloned().collect();
            for name in scan.begin_poll(&sorted) {
                last_read.insert(name.to_owned(), poll);
            }
            if poll >= 1 {
                for name in &persistent {
                    assert!(
                        last_read.get(name).is_some_and(|&seen| poll - seen <= 1),
                        "{name} was not read in polls {} and {poll}",
                        poll - 1
                    );
                }
            }
        }
    }

    #[test]
    fn metadata_key_count_limit_is_applied_before_snapshot_fields() {
        let at_limit: HashMap<String, OwnedVariant> = (0..MAX_METADATA_ENTRIES)
            .map(|i| (format!("x:{i}"), str_var("v")))
            .collect();
        assert!(snapshot_from_metadata("bus", PlaybackState::Playing, &at_limit).is_some());

        let mut oversized = at_limit;
        oversized.insert("x:over".into(), str_var("Injected title"));
        assert!(snapshot_from_metadata("bus", PlaybackState::Playing, &oversized).is_none());
    }

    #[test]
    fn hostile_album_is_sanitized_and_bounded_in_snapshot() {
        let hostile = format!("Night\u{202E}\n{}", "x ".repeat(1_000));
        let map = HashMap::from([("xesam:album".to_owned(), str_var(&hostile))]);
        let snapshot = snapshot_from_metadata("bus", PlaybackState::Paused, &map).unwrap();
        assert!(snapshot.album.starts_with("Night x x"));
        assert!(!snapshot.album.contains('\u{202E}'));
        assert!(snapshot.album.chars().count() <= MAX_TEXT_CHARS);
        assert!(!snapshot.album.ends_with(' '));

        let scalar_album = HashMap::from([("xesam:album".to_owned(), list_var(&["not text"]))]);
        let snapshot = snapshot_from_metadata("bus", PlaybackState::Paused, &scalar_album);
        assert_eq!(snapshot.unwrap().album, "");
    }

    #[tokio::test]
    async fn absent_bus_reports_unavailable_without_panicking() {
        let monitor = Monitor::start_at("unix:path=/nonexistent/devdeck-test-bus");
        tokio::time::timeout(Duration::from_secs(5), async {
            while monitor.failed_connections() == 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the monitor should attempt and fail a connection");
        assert_eq!(monitor.current(), NowPlaying::Unavailable);
        assert!(!monitor.task.is_finished());
    }
}
