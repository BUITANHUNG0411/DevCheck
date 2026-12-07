mod pty;

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    sync::{Arc, Mutex, mpsc},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::sync::{Notify, mpsc as async_mpsc, oneshot};

const OUTPUT_LIMIT: usize = 512 * 1024;
const CHUNK_SIZE: usize = 64 * 1024;
const LIVE_LIMIT: usize = 32;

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
}

impl Entry {
    fn transition(&self, next: SessionState, update: impl FnOnce(&mut Session)) -> Result<()> {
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
        let _ = self.updates.send(state.session.clone());
        tracing::debug!(id = %state.session.id, ?next, "Terminal state changed");
        self.changed.notify_waiters();
        Ok(())
    }

    fn append(&self, bytes: &[u8]) {
        let mut state = self.state.lock().unwrap();
        state.session.last_activity = now();
        let evicted = (state.output.len() + bytes.len()).saturating_sub(OUTPUT_LIMIT);
        state.output.drain(..evicted);
        state.offset += evicted as u64;
        state.output.extend(bytes);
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
            .context("Terminal exited before accepting the command")?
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
}
