mod pty;

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    sync::{Arc, Mutex, Weak, mpsc},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::sync::{Notify, mpsc as async_mpsc, oneshot};

const OUTPUT_LIMIT: usize = 512 * 1024;
const CHUNK_SIZE: usize = 64 * 1024;
const LIVE_LIMIT: usize = 32;
const ENDED_OUTPUT_LIMIT: usize = 16;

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
        }
    }
}

struct State {
    session: Session,
    commands: Option<mpsc::SyncSender<Command>>,
    output: VecDeque<u8>,
    offset: u64,
}

struct Entry {
    state: Mutex<State>,
    changed: Notify,
    updates: async_mpsc::UnboundedSender<Session>,
    supervisor: Mutex<Option<std::thread::JoinHandle<()>>>,
    ended_output: Arc<Mutex<VecDeque<Weak<Entry>>>>,
}

impl Entry {
    fn transition(
        self: &Arc<Self>,
        next: SessionState,
        update: impl FnOnce(&mut Session),
    ) -> Result<()> {
        let (snapshot, track_ended) = {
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
            let snapshot = state.session.clone();
            // Publish before releasing the session lock so a concurrent rename cannot
            // enqueue newer metadata ahead of this lifecycle snapshot.
            let _ = self.updates.send(snapshot.clone());
            (snapshot, next.finished() && !state.output.is_empty())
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
        tracing::debug!(id = %snapshot.id, ?next, "Terminal state changed");
        self.changed.notify_waiters();
        Ok(())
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
    Stop,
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
            run: "systemd-run".into(),
            ctl: "systemctl".into(),
        }
    }
}

pub struct Engine {
    sessions: Mutex<HashMap<String, Arc<Entry>>>,
    updates: async_mpsc::UnboundedSender<Session>,
    manager: ScopeManager,
    ended_output: Arc<Mutex<VecDeque<Weak<Entry>>>>,
}

impl Engine {
    pub fn new(history: Vec<Session>) -> (Self, async_mpsc::UnboundedReceiver<Session>) {
        Self::with_scope_manager(history, ScopeManager::default())
    }

    pub fn with_scope_manager(
        history: Vec<Session>,
        manager: ScopeManager,
    ) -> (Self, async_mpsc::UnboundedReceiver<Session>) {
        let (updates, rx) = async_mpsc::unbounded_channel();
        let engine = Self {
            sessions: Mutex::new(HashMap::new()),
            updates,
            manager,
            ended_output: Arc::default(),
        };
        for session in history {
            engine.insert(&mut engine.sessions.lock().unwrap(), session);
        }
        (engine, rx)
    }

    fn insert(&self, sessions: &mut HashMap<String, Arc<Entry>>, session: Session) {
        sessions.insert(
            session.id.clone(),
            Arc::new(Entry {
                state: Mutex::new(State {
                    session,
                    commands: None,
                    output: VecDeque::new(),
                    offset: 0,
                }),
                changed: Notify::new(),
                updates: self.updates.clone(),
                supervisor: Mutex::new(None),
                ended_output: Arc::clone(&self.ended_output),
            }),
        );
    }

    pub fn register(&self, name: &str, mut launch: Launch) -> Result<Session> {
        validate_name(name)?;
        ensure!(
            launch.cwd.is_absolute(),
            "Enter an absolute working directory"
        );
        launch.cwd = launch
            .cwd
            .canonicalize()
            .context("Open working directory")?;
        ensure!(launch.cwd.is_dir(), "Working path must be a directory");
        ensure!(
            launch.executable.is_absolute(),
            "Executable must be an absolute path"
        );
        let mut sessions = self.sessions.lock().unwrap();
        ensure!(
            sessions
                .values()
                .filter(|entry| !entry.state.lock().unwrap().session.state.finished())
                .count()
                < LIVE_LIMIT,
            "The limit is {LIVE_LIMIT} active terminals"
        );
        let session = Session::new(name, launch);
        self.insert(&mut sessions, session.clone());
        Ok(session)
    }

    pub fn fail_registration(&self, id: &str) -> Result<()> {
        self.entry(id)?.transition(SessionState::Failed, |session| {
            session.error = Some("Could not save the session before launch".into());
        })
    }

    pub fn start(&self, id: &str) -> Result<()> {
        let entry = self.entry(id)?;
        entry.transition(SessionState::Starting, |_| {})?;
        let (tx, rx) = mpsc::sync_channel(64);
        let launch = {
            let mut state = entry.state.lock().unwrap();
            state.commands = Some(tx);
            state.session.launch.clone()
        };
        let worker = Arc::clone(&entry);
        let manager = self.manager.clone();
        match std::thread::Builder::new()
            .name("devdeck-pty".into())
            .spawn(move || pty::run(&worker, &launch, &manager, &rx))
        {
            Ok(handle) => {
                *entry.supervisor.lock().unwrap() = Some(handle);
                Ok(())
            }
            Err(error) => {
                entry.transition(SessionState::Failed, |session| {
                    session.error = Some(error.to_string());
                })?;
                Err(error.into())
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
        let mut sessions: Vec<_> = self
            .sessions
            .lock()
            .unwrap()
            .values()
            .map(|entry| entry.state.lock().unwrap().session.clone())
            .collect();
        sessions.sort_unstable_by(|a, b| (b.created_at, &b.id).cmp(&(a.created_at, &a.id)));
        sessions
    }

    pub fn session(&self, id: &str) -> Result<Session> {
        Ok(self.entry(id)?.state.lock().unwrap().session.clone())
    }

    pub fn rename(&self, id: &str, name: &str) -> Result<()> {
        validate_name(name)?;
        let entry = self.entry(id)?;
        let mut state = entry.state.lock().unwrap();
        ensure!(
            state.session.state != SessionState::Creating,
            "Terminal is being saved"
        );
        state.session.name = name.trim().into();
        let _ = self.updates.send(state.session.clone());
        Ok(())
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

    pub async fn stop(&self, id: &str) -> Result<()> {
        if self.session(id)?.state.finished() {
            return Ok(());
        }
        self.send(id, Operation::Stop).await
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
                .register("before", Launch::shell("/tmp".into(), "/bin/sh".into()))
                .unwrap();
            let entry = engine.entry(&session.id).unwrap();
            entry.transition(SessionState::Starting, |_| {}).unwrap();
            // Discard setup publication so the next two messages are the competing writes.
            let _ = updates.try_recv();
            let entry_for_transition = Arc::clone(&entry);
            let id = session.id.clone();
            let engine_ref = &engine;
            let barrier = Arc::new(std::sync::Barrier::new(3));
            std::thread::scope(|scope| {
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
            });

            let _first = updates.try_recv().unwrap();
            let last = updates.try_recv().unwrap();
            let current = engine.session(&session.id).unwrap();
            assert_eq!(last.state, current.state);
            assert_eq!(last.name, current.name);
        }
    }

    #[test]
    fn single_append_larger_than_limit_keeps_only_newest_bytes() {
        let (engine, _) = Engine::new(Vec::new());
        let session = engine
            .register("oversized", Launch::shell("/tmp".into(), "/bin/sh".into()))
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
            .register("bounded", Launch::shell("/tmp".into(), "/bin/sh".into()))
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
        let launch = Launch::shell("/tmp".into(), "/bin/sh".into());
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
            .register("wait", Launch::shell("/tmp".into(), "/bin/sh".into()))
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
