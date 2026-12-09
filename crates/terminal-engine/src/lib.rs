pub mod directory;
#[doc(hidden)]
pub use pty::run_profile_exec_if_requested;
mod cgroup;
mod pty;
#[doc(hidden)]
pub mod test_support;

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    fs::File,
    path::PathBuf,
    sync::{
        Arc, Mutex, OnceLock, Weak,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::sync::{Notify, mpsc as async_mpsc, oneshot};

/// Checks execute access for the effective user without opening or running the file.
pub fn has_effective_execute_access(path: &std::path::Path) -> bool {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let Ok(path) = CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: path is a live, NUL-terminated string for the duration of the call.
    unsafe { libc::faccessat(libc::AT_FDCWD, path.as_ptr(), libc::X_OK, libc::AT_EACCESS) == 0 }
}

const OUTPUT_LIMIT: usize = 512 * 1024;
const CHUNK_SIZE: usize = 64 * 1024;
const LIVE_LIMIT: usize = 32;
const ENDED_OUTPUT_LIMIT: usize = 16;
const LIFECYCLE_QUEUE_CAPACITY: usize = 128;
const RENAME_ACK_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Launch {
    pub executable: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub kind: SessionKind,
    pub project_id: Option<String>,
    pub agent_id: Option<String>,
}

impl Launch {
    pub fn shell(cwd: PathBuf, executable: PathBuf) -> Self {
        Self {
            executable,
            args: vec!["-i".into()],
            cwd,
            kind: SessionKind::Shell,
            project_id: None,
            agent_id: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SessionKind {
    Shell,
    Agent,
    Run,
    InteractiveAi,
}

/// Per-launch values deliberately kept out of session metadata and diagnostics.
#[derive(Default)]
pub struct RunEnvironment(BTreeMap<String, String>);

impl RunEnvironment {
    pub fn new(values: BTreeMap<String, String>) -> Result<Self> {
        ensure!(values.len() <= 64, "Use up to 64 environment overrides");
        let mut bytes = 0;
        for (key, value) in &values {
            let mut name = key.bytes();
            ensure!(
                key.len() <= 128
                    && name
                        .next()
                        .is_some_and(|ch| ch == b'_' || ch.is_ascii_alphabetic())
                    && name.all(|ch| ch == b'_' || ch.is_ascii_alphanumeric()),
                "Invalid environment variable name"
            );
            ensure!(
                value.len() <= 16 * 1024 && !value.contains('\0'),
                "Invalid environment value"
            );
            bytes += key.len() + value.len();
        }
        ensure!(bytes <= 64 * 1024, "Environment overrides exceed 64 KiB");
        Ok(Self(values))
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum SessionState {
    Creating,
    Starting,
    Running,
    Exited,
    Failed,
    Terminating,
    Terminated,
    Detached,
    Lost,
}

impl SessionState {
    pub fn finished(self) -> bool {
        matches!(
            self,
            Self::Exited | Self::Failed | Self::Terminated | Self::Lost
        )
    }

    fn allows(self, next: Self) -> bool {
        use SessionState::*;
        matches!(
            (self, next),
            (Creating, Starting | Failed | Lost)
                | (Starting, Running | Failed | Lost)
                | (Running, Exited | Terminating | Detached | Lost)
                | (Detached, Running | Exited | Terminating | Lost)
                | (Terminating, Terminated | Lost)
        )
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    pub id: String,
    pub name: String,
    pub launch: Launch,
    pub state: SessionState,
    pub pid: Option<u32>,
    pub process_group: Option<i32>,
    pub created_at: u64,
    pub last_activity: u64,
    pub exit_code: Option<u32>,
    pub exit_signal: Option<String>,
    pub error: Option<String>,
    #[serde(
        default,
        skip_deserializing,
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub scope_cleanup_pending: bool,
}

impl Session {
    pub fn new(name: &str, launch: Launch) -> Self {
        let created_at = now();
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            name: name.trim().into(),
            launch,
            state: SessionState::Creating,
            pid: None,
            process_group: None,
            created_at,
            last_activity: created_at,
            exit_code: None,
            exit_signal: None,
            error: None,
            scope_cleanup_pending: false,
        }
    }
}

struct State {
    session: Session,
    persistence_error: Option<&'static str>,
    retry: Retry,
    commands: Option<mpsc::SyncSender<Command>>,
    output: VecDeque<u8>,
    offset: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Retry {
    Idle,
    Queued,
    Snapshotted,
    Superseded,
}

struct Entry {
    state: Mutex<State>,
    changed: Notify,
    updates: async_mpsc::Sender<LifecycleUpdate>,
    unqueued: Weak<Unqueued>,
    update_sequence: Arc<AtomicU64>,
    supervisor: Mutex<Option<std::thread::JoinHandle<()>>>,
    stop_requested: OnceLock<Instant>,
    scope_invocation: OnceLock<String>,
    scope_handle: OnceLock<crate::cgroup::ScopeHandle>,
    scope_cleanup_pending: AtomicBool,
    // Serializes cleanup with explicit retries. Only this engine's owned scopes
    // can be pending, and the flag tracks whether the direct child was collected.
    pending_scope_cleanup: Mutex<Option<bool>>,
    /// The cleanup error text last written into `session.error`, so a successful retry
    /// can clear exactly that diagnostic and keep unrelated session errors.
    scope_diagnostic: Mutex<Option<String>>,
    ended_output: Arc<Mutex<VecDeque<Weak<Entry>>>>,
}

type PersistenceError = Mutex<Option<&'static str>>;

/// One request in the engine's single bounded FIFO persistence queue.
///
/// The queue carries every write of session metadata: initial inserts, lifecycle
/// changes, renames, launch outcomes and the final shutdown batch. Its single consumer
/// processes requests one at a time and writes each session's *current* state when it
/// takes the request ([`LifecycleUpdate::sessions`]), so an older snapshot can never land
/// after a newer one.
pub struct LifecycleUpdate {
    sequence: u64,
    deferred: bool,
    target: Target,
    ack: Option<oneshot::Sender<Result<()>>>,
}

enum Target {
    /// The current state of one session; a rename carries its proposed name.
    Session {
        entry: Arc<Entry>,
        rename: Option<String>,
    },
    /// The current state of every session that is past its initial insert. The batch
    /// is submitted only before its own deadline.
    All {
        engine: Weak<EngineSessions>,
        shutdown_error: Weak<PersistenceError>,
        deadline: tokio::time::Instant,
    },
}

impl LifecycleUpdate {
    /// The metadata to write, read now from the engine's current state.
    pub fn sessions(&self) -> Vec<Session> {
        self.collect_sessions(|| {})
    }

    fn collect_sessions(&self, while_locked: impl Fn()) -> Vec<Session> {
        let snapshot = |entry: &Entry| {
            let mut state = entry.state.lock().unwrap();
            while_locked();
            if self.deferred {
                state.retry = Retry::Snapshotted;
            }
            state.session.clone()
        };
        match &self.target {
            Target::Session { entry, rename } => {
                let mut session = snapshot(entry);
                if let Some(name) = rename {
                    session.name = name.clone();
                }
                vec![session]
            }
            Target::All { engine, .. } => engine
                .upgrade()
                .map(|sessions| {
                    let entries: Vec<_> = sessions.lock().unwrap().values().cloned().collect();
                    entries
                        .iter()
                        .map(|entry| snapshot(entry))
                        // Each launch's own task writes and resolves its Creating row.
                        .filter(|session| session.state != SessionState::Creating)
                        .collect()
                })
                .unwrap_or_default(),
        }
    }

    /// The final batch's own submission deadline. Other requests follow the consumer's
    /// drain deadline.
    pub fn deadline(&self) -> Option<tokio::time::Instant> {
        match &self.target {
            Target::All { deadline, .. } => Some(*deadline),
            Target::Session { .. } => None,
        }
    }

    /// Records the durable outcome. A rename becomes visible only after its commit.
    pub fn complete(self, result: Result<()>) {
        let Self {
            sequence: _,
            deferred,
            target,
            ack,
        } = self;
        match (target, result) {
            (Target::Session { entry, rename }, Ok(())) => {
                let mut state = entry.state.lock().unwrap();
                if deferred {
                    if state.retry == Retry::Superseded
                        && let Some(unqueued) = entry.unqueued.upgrade()
                    {
                        // This transition was deferred before close and still
                        // owns its slot. Drain it even if the FIFO is closed.
                        state.retry = Retry::Queued;
                        unqueued.requeue(&entry);
                    } else {
                        state.retry = Retry::Idle;
                    }
                }
                if let Some(name) = rename {
                    state.session.name = name;
                } else if (deferred || state.persistence_error == Some(QUEUE_FULL))
                    && state.retry == Retry::Idle
                {
                    // The current state, including any write the full queue deferred,
                    // is now durable.
                    state.persistence_error = None;
                }
                drop(state);
                if let Some(ack) = ack {
                    let _ = ack.send(Ok(()));
                }
            }
            (Target::Session { entry, rename }, Err(error)) => {
                let (id, retry) = {
                    let mut state = entry.state.lock().unwrap();
                    if ack.is_none() || rename.is_some() {
                        state.persistence_error = Some(
                            "Terminal persistence is degraded: could not save a lifecycle change",
                        );
                    }
                    (
                        state.session.id.clone(),
                        deferred.then(|| entry.unqueued.upgrade()).flatten(),
                    )
                };
                // Keep a failed deferred lifecycle write in its bounded slot. It is
                // retried on the next actor turn and remains visible as degraded.
                if (ack.is_none() || rename.is_some())
                    && let Some(unqueued) = retry
                {
                    let mut state = entry.state.lock().unwrap();
                    if (deferred || state.retry == Retry::Idle) && !entry.updates.is_closed() {
                        // A failed retry moves behind FIFO work that arrived while
                        // its previous attempt was in flight. Keep retry eligibility
                        // without letting the same row starve that work forever.
                        state.retry = Retry::Queued;
                        unqueued.requeue(&entry);
                    }
                }
                let message = format!("{error:#}");
                if let Some(ack) = ack {
                    let _ = ack.send(Err(error));
                }
                // Log after acknowledging so a blocked log sink cannot delay the caller.
                tracing::error!(error = %message, id = %id, "Save terminal metadata");
            }
            (
                Target::All {
                    engine,
                    shutdown_error,
                    ..
                },
                result,
            ) => {
                if result.is_ok() {
                    if let Some(engine) = engine.upgrade() {
                        for entry in engine.lock().unwrap().values() {
                            entry.state.lock().unwrap().persistence_error = None;
                        }
                    }
                    if let Some(shutdown_error) = shutdown_error.upgrade() {
                        *shutdown_error.lock().unwrap() = None;
                    }
                }
                if let Some(ack) = ack {
                    let _ = ack.send(result);
                }
            }
        }
    }

    /// Fails a request that was never submitted, without logging.
    pub fn cancel(self, reason: &'static str) {
        if let Target::Session { entry, .. } = &self.target {
            let mut state = entry.state.lock().unwrap();
            state.persistence_error = Some(reason);
            // A discarded deferred update no longer owns the session's retry slot.
            // Nothing else will requeue it, so keeping the reservation would strand it.
            if self.deferred {
                state.retry = Retry::Idle;
            }
        }
        if let Some(ack) = self.ack {
            let _ = ack.send(Err(anyhow::anyhow!(reason)));
        }
    }
}

type EngineSessions = Mutex<HashMap<String, Arc<Entry>>>;

const QUEUE_FULL: &str = "Terminal persistence queue is full";

/// At most one deferred write per session. Registrations retain their admission slots
/// while a deferred write is queued, bounding this queue by LIVE_LIMIT.
#[derive(Default)]
struct Unqueued {
    entries: Mutex<VecDeque<(u64, Arc<Entry>)>>,
    ready: Notify,
}

impl Unqueued {
    fn requeue(&self, entry: &Arc<Entry>) {
        let sequence = entry.update_sequence.fetch_add(1, Ordering::Relaxed);
        self.entries
            .lock()
            .unwrap()
            .push_back((sequence, Arc::clone(entry)));
        self.ready.notify_one();
    }

    fn take(&self) -> Option<LifecycleUpdate> {
        let (sequence, entry) = self.entries.lock().unwrap().pop_front()?;
        Some(LifecycleUpdate {
            sequence,
            deferred: true,
            target: Target::Session {
                entry,
                rename: None,
            },
            ack: None,
        })
    }
}

/// The consumer side of the engine's persistence queue and bounded lifecycle retries.
pub struct LifecycleQueue {
    changes: async_mpsc::Receiver<LifecycleUpdate>,
    unqueued: Arc<Unqueued>,
    pending: Option<LifecycleUpdate>,
}

impl LifecycleQueue {
    /// The next request; `None` once the queue is closed and fully drained.
    pub async fn recv(&mut self) -> Option<LifecycleUpdate> {
        loop {
            if self.pending.is_none() {
                self.pending = self.changes.try_recv().ok();
            }
            let deferred_sequence = self
                .unqueued
                .entries
                .lock()
                .unwrap()
                .front()
                .map(|item| item.0);
            if let Some(update) = self.pending.take() {
                if deferred_sequence.is_some_and(|sequence| sequence < update.sequence) {
                    self.pending = Some(update);
                    return self.unqueued.take();
                }
                return Some(update);
            }
            if deferred_sequence.is_some() {
                return self.unqueued.take();
            }
            tokio::select! {
                update = self.changes.recv() => self.pending = Some(update?),
                _ = self.unqueued.ready.notified() => {},
            }
        }
    }

    /// [`LifecycleQueue::recv`] for callers outside an async runtime.
    pub fn blocking_recv(&mut self) -> Option<LifecycleUpdate> {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .ok()?
            .block_on(self.recv())
    }

    pub fn try_recv(&mut self) -> Result<LifecycleUpdate, async_mpsc::error::TryRecvError> {
        let fifo = self
            .pending
            .take()
            .map_or_else(|| self.changes.try_recv(), Ok);
        let deferred_sequence = self
            .unqueued
            .entries
            .lock()
            .unwrap()
            .front()
            .map(|item| item.0);
        match fifo {
            Ok(update) if deferred_sequence.is_some_and(|sequence| sequence < update.sequence) => {
                self.pending = Some(update);
                Ok(self.unqueued.take().unwrap())
            }
            Ok(update) => Ok(update),
            Err(error) => self.unqueued.take().ok_or(error),
        }
    }

    /// Requests waiting to be taken.
    pub fn len(&self) -> usize {
        self.changes.len()
            + usize::from(self.pending.is_some())
            + self.unqueued.entries.lock().unwrap().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Stops accepting new requests; queued and deferred ones can still be taken.
    pub fn close(&mut self) {
        // Synchronize with producers deferring a write after try_send reported Full.
        let _entries = self.unqueued.entries.lock().unwrap();
        self.changes.close();
    }

    pub fn is_closed(&self) -> bool {
        self.changes.is_closed()
    }
}

fn queue_error(error: async_mpsc::error::TrySendError<LifecycleUpdate>) -> &'static str {
    match error {
        async_mpsc::error::TrySendError::Full(_) => QUEUE_FULL,
        async_mpsc::error::TrySendError::Closed(_) => "Terminal persistence is unavailable",
    }
}

impl Entry {
    /// Queues the session's current state for persistence. A full queue defers the write
    /// to the consumer; the returned message reports the failure.
    fn queue_snapshot(self: &Arc<Self>, state: &mut State) -> Option<&'static str> {
        let sequence = self.update_sequence.fetch_add(1, Ordering::Relaxed);
        let update = LifecycleUpdate {
            sequence,
            deferred: false,
            target: Target::Session {
                entry: Arc::clone(self),
                rename: None,
            },
            ack: None,
        };
        let queue_failure = self.updates.try_send(update).err().map(queue_error);
        if let Some(message) = queue_failure {
            state.persistence_error = Some(message);
            // A full queue defers the write; the consumer retries it from the
            // current state. A closed queue has no consumer left to retry it.
            if message == QUEUE_FULL
                && let Some(unqueued) = self.unqueued.upgrade()
            {
                let mut entries = unqueued.entries.lock().unwrap();
                if !self.updates.is_closed() {
                    match state.retry {
                        Retry::Idle => {
                            state.retry = Retry::Queued;
                            debug_assert!(entries.len() < LIVE_LIMIT);
                            entries.push_back((sequence, Arc::clone(self)));
                            unqueued.ready.notify_one();
                        }
                        Retry::Snapshotted => state.retry = Retry::Superseded,
                        Retry::Queued | Retry::Superseded => {}
                    }
                }
            }
        }
        queue_failure
    }

    /// Clears the cleanup diagnostic after a successful retry. Unrelated session errors stay.
    fn clear_scope_diagnostic(self: &Arc<Self>) {
        let Some(cleanup) = self.scope_diagnostic.lock().unwrap().take() else {
            return;
        };
        let mut state = self.state.lock().unwrap();
        let Some(error) = state.session.error.clone() else {
            return;
        };
        let remaining = if error == cleanup {
            None
        } else if let Some(prefix) = error.strip_suffix(&format!(". {cleanup}")) {
            Some(prefix.to_owned()).filter(|prefix| !prefix.is_empty())
        } else {
            return;
        };
        state.session.error = remaining;
        // Persist the cleared diagnostic so a restart does not show it again.
        let _ = self.queue_snapshot(&mut state);
    }

    fn transition(
        self: &Arc<Self>,
        next: SessionState,
        update: impl FnOnce(&mut Session),
    ) -> Result<()> {
        let (id, track_ended, queue_failure) = {
            let mut state = self.state.lock().unwrap();
            ensure!(
                state.session.state.allows(next),
                "Invalid terminal transition {:?} → {next:?}",
                state.session.state
            );
            state.session.state = next;
            state.session.last_activity = now();
            update(&mut state.session);
            if next.finished() {
                state.commands = None;
            }
            // Queue snapshots in state-transition order. PTY ownership and exit
            // bookkeeping must continue even when persistence cannot accept a write.
            let queue_failure = self.queue_snapshot(&mut state);
            (
                state.session.id.clone(),
                next.finished() && !state.output.is_empty(),
                queue_failure,
            )
        };
        if track_ended {
            let evicted = {
                let mut ended = self.ended_output.lock().unwrap();
                ended.push_back(Arc::downgrade(self));
                if ended.len() > ENDED_OUTPUT_LIMIT {
                    ended.pop_front().and_then(|entry| entry.upgrade())
                } else {
                    None
                }
            };
            if let Some(oldest) = evicted {
                // Only entries that have already finished can be evicted here.
                let mut oldest = oldest.state.lock().unwrap();
                oldest.offset += oldest.output.len() as u64;
                oldest.output = VecDeque::new();
            }
        }
        if let Some(message) = queue_failure {
            tracing::warn!(id = %id, %message, "Queue terminal lifecycle");
        }
        tracing::debug!(id = %id, ?next, "Terminal state changed");
        self.changed.notify_waiters();
        Ok(())
    }

    fn session(&self, shutdown_error: Option<&PersistenceError>) -> Session {
        let state = self.state.lock().unwrap();
        let mut session = state.session.clone();
        // Include the live cleanup action in IPC snapshots only. History cannot own a scope.
        if shutdown_error.is_some() {
            session.scope_cleanup_pending = self.scope_cleanup_pending.load(Ordering::Acquire);
        }
        let message =
            shutdown_error.and_then(|error| (*error.lock().unwrap()).or(state.persistence_error));
        if let Some(message) = message {
            session.error = Some(match session.error {
                Some(error) => format!("{error}. {message}"),
                None => message.into(),
            });
        }
        session
    }

    fn append(&self, bytes: &[u8]) {
        {
            let mut state = self.state.lock().unwrap();
            state.session.last_activity = now();
            // Only the newest OUTPUT_LIMIT bytes of one append can survive; the rest is evicted.
            let skipped = bytes.len().saturating_sub(OUTPUT_LIMIT);
            let kept = &bytes[skipped..];
            // kept.len() <= OUTPUT_LIMIT, so the buffer-side eviction never exceeds the buffer.
            let evicted = (state.output.len() + kept.len()).saturating_sub(OUTPUT_LIMIT);
            state.output.drain(..evicted);
            state.offset += (skipped + evicted) as u64;
            state.output.extend(kept);
        }
        self.changed.notify_waiters();
    }
}

enum Operation {
    Input(Vec<u8>),
    Resize(u16, u16),
}

struct Command {
    operation: Operation,
    result: oneshot::Sender<Result<()>>,
}

pub struct Output {
    pub offset: u64,
    pub bytes: Vec<u8>,
    pub finished: bool,
}

/// Programs used to create and control the transient systemd user scope that owns each
/// session's process tree.
#[derive(Clone, Debug)]
pub struct ScopeManager {
    pub run: PathBuf,
    pub ctl: PathBuf,
}

impl Default for ScopeManager {
    fn default() -> Self {
        Self {
            run: systemd_tool("systemd-run"),
            ctl: systemd_tool("systemctl"),
        }
    }
}

fn systemd_tool(name: &str) -> PathBuf {
    // Scope authority comes from the system installation, independent of PATH and cwd.
    let preferred = PathBuf::from("/usr/bin").join(name);
    if preferred.is_file() && has_effective_execute_access(&preferred) {
        preferred
    } else {
        PathBuf::from("/bin").join(name)
    }
}

#[derive(Default)]
struct Supervisors {
    active_other: AtomicUsize,
    active_ai: AtomicUsize,
    unreaped: AtomicUsize,
    finished: Notify,
}

impl Supervisors {
    fn active(&self, interactive_ai: bool) -> &AtomicUsize {
        if interactive_ai {
            &self.active_ai
        } else {
            &self.active_other
        }
    }
}

struct SupervisorGuard(Arc<Supervisors>, bool);

impl Drop for SupervisorGuard {
    fn drop(&mut self) {
        if self.0.active(self.1).fetch_sub(1, Ordering::AcqRel) == 1 {
            self.0.finished.notify_waiters();
        }
    }
}

struct ShutdownRequest {
    requested_at: Instant,
    ai_deadline: Instant,
}

pub struct Engine {
    sessions: Arc<EngineSessions>,
    shutdown_error: Arc<PersistenceError>,
    updates: async_mpsc::Sender<LifecycleUpdate>,
    unqueued: Arc<Unqueued>,
    update_sequence: Arc<AtomicU64>,
    manager: ScopeManager,
    shutdown_requested: Arc<OnceLock<ShutdownRequest>>,
    supervisors: Arc<Supervisors>,
    ended_output: Arc<Mutex<VecDeque<Weak<Entry>>>>,
    spawn_supervisor: test_support::SpawnSupervisor,
    check_collection: pty::CheckCollection,
    /// The data directory lease. Each supervisor holds a duplicate until it finishes,
    /// so the lock outlives the async owner that was cancelled before the spawn.
    lease: OnceLock<File>,
}

impl Engine {
    pub fn new(history: Vec<Session>) -> (Self, LifecycleQueue) {
        Self::with_scope_manager(history, ScopeManager::default())
    }

    pub fn with_scope_manager(
        history: Vec<Session>,
        manager: ScopeManager,
    ) -> (Self, LifecycleQueue) {
        let (updates, changes) = async_mpsc::channel(LIFECYCLE_QUEUE_CAPACITY);
        let unqueued = Arc::<Unqueued>::default();
        let update_sequence = Arc::new(AtomicU64::new(0));
        let engine = Self {
            sessions: Arc::default(),
            shutdown_error: Arc::default(),
            updates,
            unqueued: Arc::clone(&unqueued),
            update_sequence,
            manager,
            shutdown_requested: Arc::default(),
            supervisors: Arc::default(),
            ended_output: Arc::default(),
            spawn_supervisor: std::thread::Builder::spawn,
            check_collection: |child| child.try_wait(),
            lease: OnceLock::new(),
        };
        for session in history {
            engine.insert(&mut engine.sessions.lock().unwrap(), session);
        }
        (
            engine,
            LifecycleQueue {
                changes,
                unqueued,
                pending: None,
            },
        )
    }

    fn insert(&self, sessions: &mut HashMap<String, Arc<Entry>>, session: Session) {
        sessions.insert(
            session.id.clone(),
            Arc::new(Entry {
                state: Mutex::new(State {
                    session,
                    persistence_error: None,
                    retry: Retry::Idle,
                    commands: None,
                    output: VecDeque::new(),
                    offset: 0,
                }),
                changed: Notify::new(),
                updates: self.updates.clone(),
                unqueued: Arc::downgrade(&self.unqueued),
                update_sequence: Arc::clone(&self.update_sequence),
                supervisor: Mutex::new(None),
                stop_requested: OnceLock::new(),
                scope_invocation: OnceLock::new(),
                scope_handle: OnceLock::new(),
                scope_cleanup_pending: AtomicBool::new(false),
                pending_scope_cleanup: Mutex::new(None),
                scope_diagnostic: Mutex::new(None),
                ended_output: Arc::clone(&self.ended_output),
            }),
        );
    }

    /// Keeps the data directory lease alive through every supervisor this engine starts.
    pub fn retain_lease(&self, lease: File) {
        // A second lease is never installed; the first one already covers the directory.
        let _ = self.lease.set(lease);
    }

    pub fn register(&self, name: &str, mut launch: Launch) -> Result<Session> {
        validate_name(name)?;
        ensure!(
            launch.cwd.is_absolute(),
            "Enter an absolute working directory"
        );
        let canonical = launch
            .cwd
            .canonicalize()
            .context("Open working directory")?;
        ensure!(canonical.is_dir(), "Working path must be a directory");
        ensure!(
            launch.project_id.is_none() || canonical == launch.cwd,
            "Project directory is unavailable"
        );
        launch.cwd = canonical;
        ensure!(
            launch.executable.is_absolute(),
            "Executable must be an absolute path"
        );
        let mut sessions = self.sessions.lock().unwrap();
        ensure!(
            sessions
                .values()
                .filter(|entry| {
                    let state = entry.state.lock().unwrap();
                    !state.session.state.finished() || state.retry != Retry::Idle
                })
                .count()
                < LIVE_LIMIT,
            "The limit is {LIVE_LIMIT} active terminals"
        );
        let session = Session::new(name, launch);
        self.insert(&mut sessions, session.clone());
        Ok(session)
    }

    pub fn fail_registration(&self, id: &str) -> Result<()> {
        self.reject_registration(id, "Could not save the session before launch")
    }

    pub fn reject_registration(&self, id: &str, reason: &str) -> Result<()> {
        self.entry(id)?.transition(SessionState::Failed, |session| {
            session.error = Some(reason.into());
        })
    }

    pub fn start(&self, id: &str) -> Result<()> {
        self.start_with_environment(id, RunEnvironment::default())
    }

    pub fn start_with_environment(&self, id: &str, environment: RunEnvironment) -> Result<()> {
        let entry = self.entry(id)?;
        ensure!(
            environment.0.is_empty()
                || matches!(
                    entry.state.lock().unwrap().session.launch.kind,
                    SessionKind::Run
                ),
            "Environment overrides require a run profile"
        );
        // Duplicate before any state change so a failure leaves the session untouched.
        let lease = self
            .lease
            .get()
            .map(File::try_clone)
            .transpose()
            .context("Duplicate the data directory lease")?;
        entry.transition(SessionState::Starting, |_| {})?;
        let (tx, rx) = mpsc::sync_channel(64);
        let launch = {
            let mut state = entry.state.lock().unwrap();
            state.commands = Some(tx);
            state.session.launch.clone()
        };
        let worker = Arc::clone(&entry);
        let manager = self.manager.clone();
        let shutdown_requested = Arc::clone(&self.shutdown_requested);
        // A failed thread spawn drops the closure and releases its reservation.
        let supervisor = self.track_supervisor(matches!(launch.kind, SessionKind::InteractiveAi));
        let check_collection = self.check_collection;
        match (self.spawn_supervisor)(
            std::thread::Builder::new().name("devdeck-pty".into()),
            Box::new(move || {
                // Released last: the lease covers the child until its cleanup finishes.
                let _lease = lease;
                let mut pending = worker.pending_scope_cleanup.lock().unwrap();
                let cleanup = pty::run(
                    &worker,
                    &launch,
                    environment,
                    &manager,
                    &rx,
                    &shutdown_requested,
                    check_collection,
                );
                if !cleanup.complete() {
                    supervisor.0.unreaped.fetch_add(1, Ordering::AcqRel);
                    if !cleanup.scope_stopped {
                        *pending = Some(cleanup.child_collected);
                        worker.scope_cleanup_pending.store(true, Ordering::Release);
                    }
                }
                drop(pending);
                drop(supervisor);
            }),
        ) {
            Ok(handle) => {
                *entry.supervisor.lock().unwrap() = Some(handle);
                Ok(())
            }
            Err(error) => {
                entry.transition(SessionState::Failed, |session| {
                    session.error = Some(error.to_string());
                })?;
                Err(error).context("Spawn terminal supervisor")
            }
        }
    }

    /// Waits until the supervisor of a started session has finished, including scope cleanup.
    pub async fn join(&self, id: &str) -> Result<()> {
        let entry = self.entry(id)?;
        let handle = entry.supervisor.lock().unwrap().take();
        if let Some(handle) = handle {
            tokio::task::spawn_blocking(move || handle.join())
                .await
                .context("Wait for terminal supervisor")?
                .map_err(|_| anyhow::anyhow!("Terminal supervisor panicked"))?;
        }
        Ok(())
    }

    pub fn list(&self) -> Vec<Session> {
        self.list_sessions(true)
    }

    /// Returns raw snapshots for the final database write at shutdown.
    pub fn persistence_snapshots(&self) -> Vec<Session> {
        self.list_sessions(false)
    }

    /// Mark in-memory lifecycle state degraded before a shutdown deadline error is
    /// returned. A writer already inside SQLite may still commit and reconcile later.
    pub fn mark_persistence_degraded(&self, message: &'static str) {
        // Snapshot collection may still hold a session lock after the deadline.
        *self.shutdown_error.lock().unwrap() = Some(message);
    }

    fn list_sessions(&self, report_persistence: bool) -> Vec<Session> {
        let shutdown_error = report_persistence.then_some(self.shutdown_error.as_ref());
        let mut sessions: Vec<_> = self
            .sessions
            .lock()
            .unwrap()
            .values()
            .map(|entry| entry.session(shutdown_error))
            .collect();
        sessions.sort_unstable_by(|a, b| (b.created_at, &b.id).cmp(&(a.created_at, &a.id)));
        sessions
    }

    pub fn session(&self, id: &str) -> Result<Session> {
        Ok(self.entry(id)?.session(Some(&self.shutdown_error)))
    }

    /// Queues a rename and returns without waiting for SQLite. The new name becomes
    /// visible after it commits; a failed write marks the session degraded.
    pub fn rename(&self, id: &str, name: &str) -> Result<()> {
        self.request_rename(id, name).map(drop)
    }

    /// Queues a rename and waits up to two seconds for its commit. An accepted rename
    /// may still commit after a timeout.
    pub async fn rename_committed(&self, id: &str, name: &str) -> Result<()> {
        let result = self.request_rename(id, name)?;
        let message = match tokio::time::timeout(RENAME_ACK_TIMEOUT, result).await {
            Ok(Ok(result)) => return result,
            Ok(Err(_)) => {
                "Terminal persistence is degraded: closed before acknowledging the rename"
            }
            Err(_) => "Terminal persistence is degraded: timed out acknowledging the rename",
        };
        self.entry(id)?.state.lock().unwrap().persistence_error = Some(message);
        Err(anyhow::anyhow!(message))
    }

    fn request_rename(&self, id: &str, name: &str) -> Result<oneshot::Receiver<Result<()>>> {
        validate_name(name)?;
        let entry = self.entry(id)?;
        let (ack, result) = oneshot::channel();
        {
            let state = entry.state.lock().unwrap();
            ensure!(
                state.session.state != SessionState::Creating,
                "Terminal is being saved"
            );
            self.updates
                .try_send(LifecycleUpdate {
                    sequence: self.update_sequence.fetch_add(1, Ordering::Relaxed),
                    deferred: false,
                    target: Target::Session {
                        entry: Arc::clone(&entry),
                        rename: Some(name.trim().into()),
                    },
                    ack: Some(ack),
                })
                .map_err(|error| anyhow::anyhow!(queue_error(error)))?;
        }
        Ok(result)
    }

    /// Writes the session's current state through the persistence queue and waits for
    /// the outcome. Used for a launch's initial insert and its resolution.
    pub async fn save(&self, id: &str) -> Result<()> {
        let entry = self.entry(id)?;
        let (ack, result) = oneshot::channel();
        self.updates
            .send(LifecycleUpdate {
                sequence: self.update_sequence.fetch_add(1, Ordering::Relaxed),
                deferred: false,
                target: Target::Session {
                    entry,
                    rename: None,
                },
                ack: Some(ack),
            })
            .await
            .map_err(|_| anyhow::anyhow!("Terminal persistence is unavailable"))?;
        result
            .await
            .context("Terminal persistence closed before saving")?
    }

    /// Queues the final batch behind every request already queued. The returned
    /// receiver resolves when the batch has committed, failed or missed `deadline`.
    pub async fn persist_all(
        &self,
        deadline: tokio::time::Instant,
    ) -> Result<oneshot::Receiver<Result<()>>> {
        let (ack, result) = oneshot::channel();
        self.updates
            .send(LifecycleUpdate {
                sequence: self.update_sequence.fetch_add(1, Ordering::Relaxed),
                deferred: false,
                target: Target::All {
                    engine: Arc::downgrade(&self.sessions),
                    shutdown_error: Arc::downgrade(&self.shutdown_error),
                    deadline,
                },
                ack: Some(ack),
            })
            .await
            .map_err(|_| anyhow::anyhow!("Terminal persistence is unavailable"))?;
        Ok(result)
    }

    /// Returns after the full frame has been written to the PTY master.
    pub async fn input(&self, id: &str, bytes: Vec<u8>) -> Result<()> {
        ensure!(bytes.len() <= CHUNK_SIZE, "Terminal input exceeds 64 KiB");
        self.send(id, Operation::Input(bytes)).await
    }

    pub async fn resize(&self, id: &str, cols: u16, rows: u16) -> Result<()> {
        ensure!(
            (1..=1000).contains(&cols) && (1..=1000).contains(&rows),
            "Invalid terminal geometry"
        );
        self.send(id, Operation::Resize(cols, rows)).await
    }

    /// Requests cancellation independently of the input and resize queue.
    pub async fn stop(&self, id: &str) -> Result<()> {
        let entry = self.entry(id)?;
        let interactive_ai = {
            let state = entry.state.lock().unwrap();
            if !state.session.state.finished() {
                ensure!(
                    state.session.state == SessionState::Starting || state.commands.is_some(),
                    "Terminal is unavailable"
                );
                entry.stop_requested.get_or_init(Instant::now);
                return Ok(());
            }
            if !entry.scope_cleanup_pending.load(Ordering::Acquire) {
                return Ok(());
            }
            matches!(state.session.launch.kind, SessionKind::InteractiveAi)
        };

        self.spawn_scope_cleanup(entry, interactive_ai, Instant::now() + pty::STOP_BUDGET)
            .await
            .context("Wait for terminal scope cleanup")?
    }

    fn track_supervisor(&self, interactive_ai: bool) -> SupervisorGuard {
        self.supervisors
            .active(interactive_ai)
            .fetch_add(1, Ordering::AcqRel);
        SupervisorGuard(Arc::clone(&self.supervisors), interactive_ai)
    }

    fn spawn_scope_cleanup(
        &self,
        entry: Arc<Entry>,
        interactive_ai: bool,
        deadline: Instant,
    ) -> tokio::task::JoinHandle<Result<()>> {
        let manager = self.manager.clone();
        let supervisor = self.track_supervisor(interactive_ai);
        tokio::task::spawn_blocking(move || {
            let mut pending = entry.pending_scope_cleanup.lock().unwrap();
            if let Some(child_collected) = *pending {
                pty::retry_scope_cleanup(&entry, &manager, deadline)?;
                entry.clear_scope_diagnostic();
                *pending = None;
                entry.scope_cleanup_pending.store(false, Ordering::Release);
                if child_collected {
                    supervisor.0.unreaped.fetch_sub(1, Ordering::AcqRel);
                }
            }
            Ok(())
        })
    }

    /// Signals all supervisors independently of their bounded command queues.
    pub fn request_shutdown(&self) {
        self.request_shutdown_before(Instant::now() + pty::STOP_BUDGET);
    }

    /// Signals shutdown and supplies the cutoff for interactive AI scope cleanup.
    pub fn request_shutdown_before(&self, ai_deadline: Instant) {
        self.shutdown_requested.get_or_init(|| ShutdownRequest {
            requested_at: Instant::now(),
            ai_deadline,
        });
    }

    pub fn has_active_supervisors(&self) -> bool {
        self.supervisors.active_other.load(Ordering::Acquire) != 0
            || self.supervisors.active_ai.load(Ordering::Acquire) != 0
    }

    /// Number of finished sessions whose process scope could not be confirmed stopped.
    pub fn unreaped_scopes(&self) -> usize {
        self.supervisors.unreaped.load(Ordering::Acquire)
    }

    /// Waits until admitted supervisors have passed their process spawn path.
    /// Call once launch admission is closed and all launch tasks have resolved.
    pub async fn wait_for_startups(&self) -> Result<()> {
        if !self.has_active_supervisors() {
            return Ok(());
        }
        let sessions = Arc::clone(&self.sessions);
        let starting = tokio::task::spawn_blocking(move || {
            sessions
                .lock()
                .unwrap()
                .values()
                .filter(|entry| entry.state.lock().unwrap().session.state == SessionState::Starting)
                .cloned()
                .collect::<Vec<_>>()
        })
        .await
        .context("Find starting terminal supervisors")?;
        for entry in starting {
            loop {
                let changed = entry.changed.notified();
                if entry.state.lock().unwrap().session.state != SessionState::Starting {
                    break;
                }
                changed.await;
            }
        }
        Ok(())
    }

    /// Waits for active supervisors to finish. Call after closing launch admission.
    pub async fn wait_for_supervisors(&self) {
        self.wait_while(|| self.has_active_supervisors()).await;
    }

    /// Waits for shell, agent and profile supervisors using their original shutdown budget.
    pub async fn wait_for_other_supervisors(&self) {
        self.wait_while(|| self.supervisors.active_other.load(Ordering::Acquire) != 0)
            .await;
    }

    /// Start pending AI scope retries without waiting for launch admission to drain.
    pub fn retry_pending_ai_scopes_before(&self, deadline: tokio::time::Instant) {
        let deadline = deadline.into_std();
        if Instant::now() >= deadline || self.unreaped_scopes() == 0 {
            return;
        }
        for entry in self.sessions.lock().unwrap().values() {
            if entry.scope_cleanup_pending.load(Ordering::Acquire)
                && matches!(
                    entry.state.lock().unwrap().session.launch.kind,
                    SessionKind::InteractiveAi
                )
            {
                drop(self.spawn_scope_cleanup(Arc::clone(entry), true, deadline));
            }
        }
    }

    /// Wait for running AI supervisors and retry any scopes still pending afterward.
    pub async fn settle_ai_scopes_before(&self, deadline: tokio::time::Instant) -> Result<()> {
        let active = || self.supervisors.active_ai.load(Ordering::Acquire) != 0;
        tokio::time::timeout_at(deadline, async {
            self.wait_while(active).await;
            self.retry_pending_ai_scopes_before(deadline);
            self.wait_while(active).await;
        })
        .await
        .context("Wait for AI terminal scope cleanup")
    }

    async fn wait_while(&self, active: impl Fn() -> bool) {
        loop {
            // notify_waiters also wakes a Notified created before its first poll.
            let finished = self.supervisors.finished.notified();
            if !active() {
                return;
            }
            finished.await;
        }
    }

    pub async fn read(&self, id: &str, offset: u64) -> Result<Output> {
        let entry = self.entry(id)?;
        let waiting = entry.changed.notified();
        tokio::pin!(waiting);
        waiting.as_mut().enable();
        let current = Self::snapshot(&entry, offset)?;
        if !current.bytes.is_empty() || current.finished {
            return Ok(current);
        }
        let _ = tokio::time::timeout(Duration::from_millis(500), waiting).await;
        Self::snapshot(&entry, offset)
    }

    fn snapshot(entry: &Entry, offset: u64) -> Result<Output> {
        let state = entry.state.lock().unwrap();
        let offset = offset.max(state.offset);
        let skip = offset - state.offset;
        ensure!(
            skip <= state.output.len() as u64,
            "Terminal output offset is invalid"
        );
        let bytes: Vec<_> = state
            .output
            .iter()
            .skip(skip as usize)
            .take(CHUNK_SIZE)
            .copied()
            .collect();
        Ok(Output {
            offset,
            finished: state.session.state.finished()
                && skip as usize + bytes.len() == state.output.len(),
            bytes,
        })
    }

    fn entry(&self, id: &str) -> Result<Arc<Entry>> {
        self.sessions
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .context("Terminal session was not found")
    }

    async fn send(&self, id: &str, operation: Operation) -> Result<()> {
        let entry = self.entry(id)?;
        let (result, rx) = oneshot::channel();
        {
            let state = entry.state.lock().unwrap();
            let Some(commands) = &state.commands else {
                bail!("Terminal is unavailable")
            };
            commands
                .try_send(Command { operation, result })
                .context("Terminal command queue is unavailable")?;
        }
        rx.await
            .context("Terminal exited before processing the command")?
    }
}

fn validate_name(name: &str) -> Result<()> {
    ensure!(
        !name.trim().is_empty()
            && name.trim().chars().count() <= 80
            && !name.chars().any(char::is_control),
        "Use a terminal name of 1–80 printable characters"
    );
    Ok(())
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_environment_rejects_empty_assignment_and_nul_keys() {
        for key in ["", "KEY=VALUE", "KEY\0VALUE"] {
            assert!(RunEnvironment::new([(key.into(), "value".into())].into()).is_err());
        }
    }

    #[tokio::test]
    async fn cancel_run_while_input_queue_is_full_stops_the_process_tree() {
        use std::{fs, os::unix::fs::PermissionsExt, path::Path};
        use tokio::time::{sleep, timeout};

        let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        fs::create_dir(&root).unwrap();
        let fixture = |name: &str, body: &str| {
            let path = root.join(name);
            fs::write(&path, body).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
            path
        };
        let run = fixture("run", "#!/bin/sh\nshift 14\nexec \"$@\"\n");
        let job = fixture(
            "job",
            r#"#!/usr/bin/python3
import os
from pathlib import Path
import signal
import subprocess
import sys
import time

signal.signal(signal.SIGHUP, signal.SIG_IGN)
child = subprocess.Popen(["/bin/sleep", "8"])
Path(sys.argv[0] + ".child").write_text(str(child.pid))
request = Path(sys.argv[0] + ".kill")
while child.poll() is None:
    if request.exists():
        child.kill()
        break
    time.sleep(.01)
child.wait()
Path(sys.argv[0] + ".reaped").touch()
os.execv("/bin/sleep", ["sleep", "8"])
"#,
        );
        let ctl = fixture(
            "ctl",
            r#"#!/bin/sh
case "$2" in
    show)
        if [ ! -f "$0.checking" ]; then
            while [ ! -s "${0%/*}/job.child" ]; do sleep .01; done
            : > "$0.checking"
            while [ ! -f "$0.release" ]; do sleep .01; done
            echo LoadState=not-found
            exit 1
        fi
        printf 'ActiveState=active\nInvocationID=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n'
        ;;
    kill)
        if [ "$5" = SIGKILL ] && [ ! -f "${0%/*}/job.reaped" ]; then
            : > "${0%/*}/job.kill"
            while [ ! -f "${0%/*}/job.reaped" ]; do sleep .01; done
        fi
        ;;
esac
exit 0
"#,
        );
        let (engine, _changes) = Engine::with_scope_manager(vec![], ScopeManager { run, ctl });
        let session = engine
            .register(
                "full queue",
                Launch {
                    executable: job,
                    args: vec![],
                    cwd: root.clone(),
                    kind: SessionKind::Run,
                    project_id: Some("test".into()),
                    agent_id: None,
                },
            )
            .unwrap();
        engine.start(&session.id).unwrap();
        timeout(Duration::from_secs(2), async {
            while !root.join("ctl.checking").exists() {
                sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        let pid = fs::read_to_string(root.join("job.child")).unwrap();
        let child = PathBuf::from(format!("/proc/{}", pid.trim()));
        assert!(child.exists());

        let entry = engine.entry(&session.id).unwrap();
        {
            let state = entry.state.lock().unwrap();
            let sender = state.commands.as_ref().unwrap();
            loop {
                let (result, _) = oneshot::channel();
                match sender.try_send(Command {
                    operation: Operation::Input(vec![b'x']),
                    result,
                }) {
                    Ok(()) => {}
                    Err(mpsc::TrySendError::Full(_)) => break,
                    Err(error) => panic!("{error}"),
                }
            }
        }
        let requested = engine.stop(&session.id).await;
        fs::write(root.join("ctl.release"), "").unwrap();
        if requested.is_err() {
            // Finish fixture cleanup even if cancellation regresses to a queue error.
            engine.request_shutdown();
        }
        timeout(Duration::from_secs(5), engine.join(&session.id))
            .await
            .unwrap()
            .unwrap();
        let stopped = engine.session(&session.id).unwrap();
        assert_eq!(stopped.state, SessionState::Terminated);
        assert_eq!(engine.unreaped_scopes(), 0);
        assert!(!Path::new(&format!("/proc/{}", stopped.pid.unwrap())).exists());
        assert!(!child.exists());
        fs::remove_dir_all(root).unwrap();
        requested.unwrap();
    }

    #[tokio::test]
    async fn lifecycle_queue_drains_outstanding_send_permit_after_close() {
        let (engine, mut updates) = Engine::new(Vec::new());
        let session = engine
            .register(
                "queued",
                Launch::shell(std::env::current_dir().unwrap(), "/bin/sh".into()),
            )
            .unwrap();
        engine.reject_registration(&session.id, "rejected").unwrap();
        let update = updates.try_recv().unwrap();
        let permit = engine.updates.try_reserve().unwrap();
        updates.close();

        assert!(matches!(
            updates.try_recv(),
            Err(async_mpsc::error::TryRecvError::Empty)
        ));
        let received = {
            let mut draining = std::pin::pin!(updates.recv());
            let waiting =
                std::future::poll_fn(|cx| std::task::Poll::Ready(draining.as_mut().poll(cx))).await;
            assert!(
                waiting.is_pending(),
                "drain ended with an outstanding permit"
            );
            permit.send(update);
            draining.await.unwrap()
        };
        assert_eq!(received.sessions()[0].id, session.id);
        assert!(updates.recv().await.is_none());
    }

    #[tokio::test]
    async fn lifecycle_queue_try_recv_reports_disconnected_when_closed_and_drained() {
        let (engine, mut updates) = Engine::new(Vec::new());
        let session = engine
            .register(
                "queued",
                Launch::shell(std::env::current_dir().unwrap(), "/bin/sh".into()),
            )
            .unwrap();
        engine.reject_registration(&session.id, "rejected").unwrap();
        updates.close();
        assert_eq!(updates.try_recv().unwrap().sessions()[0].id, session.id);
        assert!(matches!(
            updates.try_recv(),
            Err(async_mpsc::error::TryRecvError::Disconnected)
        ));
    }

    #[tokio::test]
    async fn lifecycle_queue_len_counts_prefetched_update() {
        let mut ended = Session::new(
            "ended",
            Launch::shell(std::env::current_dir().unwrap(), "/bin/sh".into()),
        );
        ended.state = SessionState::Exited;
        let (engine, mut updates) = Engine::new(vec![ended.clone()]);
        let rejected = engine.register("rejected", ended.launch.clone()).unwrap();
        for _ in 0..LIFECYCLE_QUEUE_CAPACITY {
            engine.rename(&ended.id, "queued").unwrap();
        }
        engine
            .reject_registration(&rejected.id, "rejected")
            .unwrap();
        for _ in 0..LIFECYCLE_QUEUE_CAPACITY {
            assert_eq!(updates.try_recv().unwrap().sessions()[0].id, ended.id);
        }
        engine.rename(&ended.id, "prefetched").unwrap();

        // Receiving the older deferred update leaves the newer rename prefetched.
        let retry = updates.recv().await.unwrap();
        assert_eq!(retry.sessions()[0].id, rejected.id);
        retry.complete(Ok(()));
        assert_eq!(updates.len(), 1);
        assert!(!updates.is_empty());
        assert_eq!(updates.try_recv().unwrap().sessions()[0].name, "prefetched");
        assert!(updates.is_empty());
    }

    #[test]
    fn supervisor_status_does_not_wait_for_session_locks() {
        let (engine, _) = Engine::new(Vec::new());
        let session = engine
            .register(
                "registered",
                Launch::shell(std::env::current_dir().unwrap(), "/bin/sh".into()),
            )
            .unwrap();
        let entry = engine.entry(&session.id).unwrap();
        std::thread::scope(|scope| {
            let sessions = engine.sessions.lock().unwrap();
            let state = entry.state.lock().unwrap();
            let (send, receive) = mpsc::channel();
            let engine = &engine;
            scope.spawn(move || send.send(engine.has_active_supervisors()).unwrap());
            let active = receive.recv_timeout(Duration::from_secs(1));
            drop(state);
            drop(sessions);
            assert!(!active.expect("supervisor status waited for a session lock"));
        });
    }

    #[test]
    fn terminal_state_transitions_require_successful_start() {
        use SessionState::*;
        assert!(Creating.allows(Starting));
        assert!(!Creating.allows(Running));
        assert!(Starting.allows(Failed));
        assert!(!Failed.allows(Running));
        assert!(Running.allows(Terminating));
        assert!(Terminating.allows(Terminated));
        assert!(!Lost.allows(Running));
    }

    #[test]
    fn concurrent_rename_cannot_publish_stale_lifecycle_metadata_last() {
        for _ in 0..256 {
            // Each race uses a fresh engine so completed iterations do not exhaust
            // the 32 active terminal limit before later races can run.
            let (engine, mut updates) = Engine::new(Vec::new());
            let session = engine
                .register(
                    "before",
                    Launch::shell(std::env::current_dir().unwrap(), "/bin/sh".into()),
                )
                .unwrap();
            let entry = engine.entry(&session.id).unwrap();
            entry.transition(SessionState::Starting, |_| {}).unwrap();
            // Discard setup publication so the next two messages are the competing writes.
            let _ = updates.try_recv();
            let entry_for_transition = Arc::clone(&entry);
            let id = session.id.clone();
            let engine_ref = &engine;
            let barrier = Arc::new(std::sync::Barrier::new(3));
            let last = std::thread::scope(|scope| {
                let transition_barrier = Arc::clone(&barrier);
                scope.spawn(move || {
                    transition_barrier.wait();
                    entry_for_transition
                        .transition(SessionState::Running, |_| {})
                        .unwrap();
                });
                let rename_barrier = Arc::clone(&barrier);
                scope.spawn(move || {
                    rename_barrier.wait();
                    engine_ref.rename(&id, "renamed").unwrap();
                });
                barrier.wait();
                let first = updates.blocking_recv().unwrap();
                first.complete(Ok(()));
                let last = updates.blocking_recv().unwrap();
                let snapshot = last.sessions().remove(0);
                last.complete(Ok(()));
                snapshot
            });
            let current = engine.session(&session.id).unwrap();
            assert_eq!(last.state, current.state);
            assert_eq!(last.name, current.name);
        }
    }

    #[test]
    fn rename_times_out_while_commit_acknowledgement_is_pending() {
        let mut session = Session::new(
            "original",
            Launch::shell(std::env::current_dir().unwrap(), "/bin/sh".into()),
        );
        session.state = SessionState::Exited;
        let (engine, mut updates) = Engine::new(vec![session.clone()]);
        std::thread::scope(|scope| {
            let (returned, result) = mpsc::sync_channel(1);
            let engine = &engine;
            let id = &session.id;
            scope.spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_time()
                    .build()
                    .unwrap();
                let _ = returned.send(runtime.block_on(engine.rename_committed(id, "pending")));
            });
            let update = updates.blocking_recv().unwrap();
            let rename = result.recv_timeout(Duration::from_millis(2500));
            drop(update);
            assert!(
                rename
                    .unwrap()
                    .unwrap_err()
                    .to_string()
                    .contains("timed out")
            );
        });
        let current = engine.session(&session.id).unwrap();
        assert_eq!(current.name, "original");
        assert!(current.error.unwrap().contains("degraded"));
    }

    #[test]
    fn full_lifecycle_queue_rejects_rename_and_retries_unqueued_exit() {
        let (engine, mut updates) = Engine::new(Vec::new());
        let session = engine
            .register(
                "original",
                Launch::shell(std::env::current_dir().unwrap(), "/bin/sh".into()),
            )
            .unwrap();
        let entry = engine.entry(&session.id).unwrap();
        entry.transition(SessionState::Starting, |_| {}).unwrap();
        entry.transition(SessionState::Running, |_| {}).unwrap();
        let mut queued = 2;
        while queued < 128 {
            let other = engine
                .register(
                    "other",
                    Launch::shell(std::env::current_dir().unwrap(), "/bin/sh".into()),
                )
                .unwrap();
            let other = engine.entry(&other.id).unwrap();
            other.transition(SessionState::Starting, |_| {}).unwrap();
            other.transition(SessionState::Running, |_| {}).unwrap();
            other.transition(SessionState::Exited, |_| {}).unwrap();
            queued += 3;
        }
        assert_eq!(queued, 128);
        let error = engine.rename(&session.id, "rejected").unwrap_err();
        assert!(error.to_string().contains("queue is full"));
        entry.transition(SessionState::Exited, |_| {}).unwrap();
        let current = engine.session(&session.id).unwrap();
        assert_eq!(current.name, "original");
        assert_eq!(current.state, SessionState::Exited);
        assert!(current.error.unwrap().contains("queue is full"));
        assert_eq!((0..128).filter(|_| updates.try_recv().is_ok()).count(), 128);
        // The deferred exit is retried from the session's current state, once.
        let retry = updates.try_recv().unwrap();
        let saved = retry.sessions();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].id, session.id);
        assert_eq!(saved[0].state, SessionState::Exited);
        retry.complete(Ok(()));
        assert!(engine.session(&session.id).unwrap().error.is_none());
        assert!(matches!(
            updates.try_recv(),
            Err(async_mpsc::error::TryRecvError::Empty)
        ));
    }

    #[tokio::test]
    async fn production_receive_preserves_fifo_before_deferred_lifecycle_update() {
        let (engine, mut updates) = Engine::new(Vec::new());
        let session = engine
            .register(
                "exit",
                Launch::shell(std::env::current_dir().unwrap(), "/bin/sh".into()),
            )
            .unwrap();
        let entry = engine.entry(&session.id).unwrap();
        entry.transition(SessionState::Starting, |_| {}).unwrap();
        entry.transition(SessionState::Running, |_| {}).unwrap();
        let mut queued = 2;
        while queued < LIFECYCLE_QUEUE_CAPACITY {
            let other = engine
                .register(
                    "filler",
                    Launch::shell(std::env::current_dir().unwrap(), "/bin/sh".into()),
                )
                .unwrap();
            let other = engine.entry(&other.id).unwrap();
            other.transition(SessionState::Starting, |_| {}).unwrap();
            other.transition(SessionState::Running, |_| {}).unwrap();
            other.transition(SessionState::Exited, |_| {}).unwrap();
            queued += 3;
        }
        entry.transition(SessionState::Exited, |_| {}).unwrap();
        let mut accepted = Vec::with_capacity(LIFECYCLE_QUEUE_CAPACITY);
        for _ in 0..LIFECYCLE_QUEUE_CAPACITY {
            accepted.push(updates.recv().await.unwrap().sequence);
        }
        let deferred = updates.recv().await.unwrap();
        let deferred_sequence = deferred.sequence;
        assert!(
            accepted
                .iter()
                .all(|sequence| *sequence < deferred_sequence)
        );
        engine.rename(&session.id, "renamed").unwrap();
        deferred.complete(Err(anyhow::anyhow!("injected write failure")));
        let rename = updates.recv().await.unwrap();
        assert!(matches!(
            &rename.target,
            Target::Session {
                rename: Some(_),
                ..
            }
        ));
        rename.complete(Ok(()));
        let retry = tokio::time::timeout(Duration::from_secs(1), updates.recv())
            .await
            .expect("failed deferred update was not available for retry")
            .unwrap();
        assert!(retry.deferred);
        assert!(retry.sequence > deferred_sequence);
        retry.complete(Err(anyhow::anyhow!("injected repeated write failure")));
        let retry_again = tokio::time::timeout(Duration::from_secs(1), updates.recv())
            .await
            .expect("failed deferred update was not available for retry")
            .unwrap();
        assert!(retry_again.deferred);
        retry_again.complete(Ok(()));
        assert!(engine.session(&session.id).unwrap().error.is_none());
    }

    #[test]
    fn single_append_larger_than_limit_keeps_only_newest_bytes() {
        let (engine, _) = Engine::new(Vec::new());
        let session = engine
            .register(
                "oversized",
                Launch::shell(std::env::current_dir().unwrap(), "/bin/sh".into()),
            )
            .unwrap();
        let entry = engine.entry(&session.id).unwrap();
        let mut bytes = vec![b'a'; OUTPUT_LIMIT];
        bytes.extend_from_slice(&[b'b'; 1024]);
        entry.append(&bytes);
        let output = Engine::snapshot(&entry, 0).unwrap();
        assert_eq!(output.offset, 1024);
        assert_eq!(output.bytes.len(), CHUNK_SIZE);
        assert!(output.bytes.iter().all(|byte| *byte == b'a'));
        // The retained tail is the 1 KiB of 'b' that arrived last.
        let tail = Engine::snapshot(&entry, OUTPUT_LIMIT as u64).unwrap();
        assert_eq!(tail.bytes, vec![b'b'; 1024]);
    }

    #[test]
    fn history_indicates_when_older_bytes_were_evicted() {
        let (engine, _) = Engine::new(Vec::new());
        let session = engine
            .register(
                "bounded",
                Launch::shell(std::env::current_dir().unwrap(), "/bin/sh".into()),
            )
            .unwrap();
        let entry = engine.entry(&session.id).unwrap();
        for _ in 0..128 {
            entry.append(&[b'x'; 8192]);
        }
        let output = Engine::snapshot(&entry, 0).unwrap();
        assert_eq!(output.offset, OUTPUT_LIMIT as u64);
        assert_eq!(output.bytes.len(), CHUNK_SIZE);
    }

    #[test]
    fn oldest_finished_output_is_evicted_without_removing_session_metadata() {
        let (engine, _) = Engine::new(Vec::new());
        let launch = Launch::shell(std::env::current_dir().unwrap(), "/bin/sh".into());
        let mut sessions = Vec::new();
        for _ in 0..=ENDED_OUTPUT_LIMIT {
            let session = engine.register("completed", launch.clone()).unwrap();
            let entry = engine.entry(&session.id).unwrap();
            entry.transition(SessionState::Starting, |_| {}).unwrap();
            entry.transition(SessionState::Running, |_| {}).unwrap();
            entry.append(b"output");
            entry.transition(SessionState::Exited, |_| {}).unwrap();
            sessions.push(session.id);
        }

        let oldest = engine.entry(&sessions[0]).unwrap();
        let output = Engine::snapshot(&oldest, 0).unwrap();
        assert!(output.finished);
        assert!(output.bytes.is_empty());
        assert_eq!(output.offset, 6);
        assert_eq!(
            engine.session(&sessions[0]).unwrap().state,
            SessionState::Exited
        );
        for id in &sessions[1..] {
            let entry = engine.entry(id).unwrap();
            let output = Engine::snapshot(&entry, 0).unwrap();
            assert_eq!(output.offset, 0);
            assert_eq!(output.bytes, b"output");
        }
    }

    #[tokio::test]
    async fn read_wakes_on_append_and_rejects_invalid_future_offset() {
        let (engine, _) = Engine::new(Vec::new());
        let session = engine
            .register(
                "wait",
                Launch::shell(std::env::current_dir().unwrap(), "/bin/sh".into()),
            )
            .unwrap();
        let entry = engine.entry(&session.id).unwrap();

        let read = engine.read(&session.id, 0);
        let append = async {
            tokio::task::yield_now().await;
            entry.append(b"hello");
        };
        let (read_result, ()) = tokio::join!(read, append);
        let chunk = read_result.unwrap();
        assert_eq!(chunk.offset, 0);
        assert_eq!(chunk.bytes, b"hello");
        assert!(!chunk.finished);

        let error = engine.read(&session.id, 6).await.err().unwrap();
        assert!(error.to_string().contains("offset"));
        assert!(engine.read(&session.id, u64::MAX).await.is_err());
    }
}

#[cfg(test)]
mod lifecycle_regressions {
    use super::*;

    /// BL-020: a deferred update discarded at the deadline releases its retry reservation,
    /// so a later successful final batch cannot leave the session reserved with nothing queued.
    #[tokio::test]
    async fn cancelled_deferred_update_releases_its_retry_reservation() {
        let (engine, mut changes) = Engine::new(Vec::new());
        let session = engine
            .register(
                "deferred",
                Launch::shell(std::env::temp_dir(), "/bin/sh".into()),
            )
            .unwrap();
        let entry = engine.entry(&session.id).unwrap();
        entry.state.lock().unwrap().retry = Retry::Queued;
        engine.unqueued.requeue(&entry);

        let update = changes.recv().await.unwrap();
        assert!(update.deferred);
        update.cancel("Terminal persistence is degraded");

        assert!(entry.state.lock().unwrap().retry == Retry::Idle);
        assert!(changes.is_empty());
    }

    /// BL-041: a retry of a pending scope cleanup that succeeds clears the cleanup
    /// diagnostic it resolves, persists the cleared state, and keeps an unrelated error.
    #[tokio::test]
    async fn successful_cleanup_retry_clears_only_the_resolved_diagnostic() {
        use std::os::unix::fs::PermissionsExt;

        let root = std::env::temp_dir().join(format!("devdeck-bl041-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let count = root.join("count");
        let ctl = root.join("ctl");
        // The first two stop attempts fail; later attempts succeed.
        std::fs::write(
            &ctl,
            format!(
                "#!/bin/sh\ncase \"$2\" in\n show) printf 'ActiveState=active\\nInvocationID=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\\n';;\n kill|stop)\n  n=$(cat '{0}' 2>/dev/null || echo 0); n=$((n+1)); echo $n > '{0}'\n  if [ $n -le 2 ]; then echo transient >&2; exit 1; fi;;\nesac\nexit 0\n",
                count.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&ctl, std::fs::Permissions::from_mode(0o700)).unwrap();
        let (engine, mut changes) = Engine::with_scope_manager(
            Vec::new(),
            ScopeManager {
                run: root.join("unused-run"),
                ctl,
            },
        );
        let session = engine
            .register(
                "cleanup",
                Launch::shell(std::env::temp_dir(), "/bin/sh".into()),
            )
            .unwrap();
        let entry = engine.entry(&session.id).unwrap();
        // The state an earlier failed cleanup left behind: the session exited, its scope is
        // still pending, and the cleanup error is joined with an unrelated failure.
        entry
            .scope_invocation
            .set("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into())
            .unwrap();
        {
            let mut state = entry.state.lock().unwrap();
            state.session.state = SessionState::Exited;
            state.session.error = Some("pty read failed. scope still active".into());
        }
        *entry.scope_diagnostic.lock().unwrap() = Some("scope still active".into());
        *entry.pending_scope_cleanup.lock().unwrap() = Some(false);
        entry.scope_cleanup_pending.store(true, Ordering::Release);

        // The retry path: stop waits for the pending cleanup, which succeeds on a later attempt.
        engine.stop(&session.id).await.unwrap();

        assert_eq!(
            entry.state.lock().unwrap().session.error.as_deref(),
            Some("pty read failed")
        );
        let update = changes
            .try_recv()
            .expect("the cleared state must be queued");
        assert_eq!(
            update.sessions()[0].error.as_deref(),
            Some("pty read failed")
        );
        assert!(!entry.scope_cleanup_pending.load(Ordering::Acquire));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
