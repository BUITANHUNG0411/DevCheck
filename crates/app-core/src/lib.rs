pub mod ai_cli;
pub mod focus;
pub mod git;
pub mod headless;
pub mod media;
pub mod profiles;
pub mod projects;

use anyhow::{Context, Result, anyhow, ensure};
use devdeck_persistence::Store;
use devdeck_terminal::{
    Engine, Launch, LifecycleQueue, LifecycleUpdate, RunEnvironment, Session, SessionKind,
};
use std::{
    fs::{File, OpenOptions},
    path::Path,
    sync::Arc,
    time::Duration,
};
use tokio::{
    sync::watch,
    time::{Instant, timeout_at},
};

const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);
const OTHER_SUPERVISOR_TIMEOUT: Duration = Duration::from_secs(3);
const FINAL_BATCH_RESERVE: Duration = Duration::from_millis(500);
const SHUTDOWN_PERSISTENCE_ERROR: &str =
    "Terminal persistence is degraded: shutdown deadline expired";
const SHUTDOWN_REJECTION: &str = "DevDeck shut down before the terminal launched";

/// Desktop core: owns the terminal engine, the persistence actor and launch admission.
///
/// After [`Store::recover`] returns, the persistence actor is the only writer of
/// terminal metadata. Every write (initial insert, lifecycle change, rename, launch
/// outcome, final shutdown batch) travels through the engine's single bounded FIFO
/// queue and is written from the session's current state when the actor takes it.
pub struct App {
    engine: Arc<Engine>,
    /// Project records and completed terminal history.
    store: Store,
    /// Holds the ownership lease through launch resolution and the last write.
    persistence: actor::Handle,
    admission: Arc<watch::Sender<Admission>>,
    /// `None` for an App assembled without a media monitor (tests).
    media: Option<media::Monitor>,
    focus: Option<focus::Handle>,
    headless: headless::Runner,
}

/// Launch admission. `pending` counts launch tasks that have not resolved yet;
/// `unrecorded` counts launches whose outcome write failed and that only a committed
/// final batch can reconcile.
#[derive(Default)]
struct Admission {
    closed: bool,
    pending: usize,
    unrecorded: usize,
}

/// Holds one pending-launch slot until the App-owned launch task finishes.
struct LaunchSlot(Arc<watch::Sender<Admission>>);

impl Drop for LaunchSlot {
    fn drop(&mut self) {
        self.0.send_modify(|admission| admission.pending -= 1);
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.close_admission();
    }
}

impl App {
    pub async fn open(data: &Path) -> Result<Self> {
        Self::open_with_media(data, media::Monitor::start()).await
    }

    /// Opens with a caller-supplied media monitor, such as one bound to a private bus.
    #[doc(hidden)]
    pub async fn open_with_media(data: &Path, media: media::Monitor) -> Result<Self> {
        std::fs::create_dir_all(data).context("Create DevDeck data directory")?;
        let ownership = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(data.join("instance.lock"))?;
        ownership
            .try_lock()
            .context("DevDeck already owns this data directory")?;
        let db = data.join("devdeck.sqlite");
        // Startup runs in its own task so that cancelling this future cannot release the
        // lease while a submitted SQLite COMMIT is still unresolved in the store worker.
        let startup_lease = ownership.try_clone()?;
        let (store, history, queued) = tokio::spawn(async move {
            let _lease = startup_lease;
            let store = Store::open(&db).await?;
            #[cfg(test)]
            while tests_startup_gate::is_held(&db) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            let history = store.recover().await?;
            store.recover_focus().await?;
            let queued = store.recover_headless().await?;
            anyhow::Ok((store, history, queued))
        })
        .await
        .context("DevDeck startup task failed")??;
        let (engine, changes) = Engine::new(history);
        engine.retain_lease(ownership.try_clone()?);
        let focus = focus::Handle::spawn(store.clone(), ownership.try_clone()?);
        let headless = headless::Runner::owned(ownership.try_clone()?, queued);
        let mut app = Self::assemble(store, Arc::new(engine), changes, ownership);
        app.focus = Some(focus);
        app.headless = headless;
        app.media = Some(media);
        Ok(app)
    }

    fn assemble(
        store: Store,
        engine: Arc<Engine>,
        changes: LifecycleQueue,
        ownership: File,
    ) -> Self {
        Self::assemble_with(store, engine, changes, ownership, LifecycleUpdate::sessions)
    }

    fn assemble_with(
        store: Store,
        engine: Arc<Engine>,
        changes: LifecycleQueue,
        ownership: File,
        collect: actor::Collect,
    ) -> Self {
        let admission = Arc::new(watch::Sender::new(Admission::default()));
        let launches = Some((Arc::clone(&engine), admission.subscribe()));
        Self {
            persistence: actor::Handle::spawn_with(
                store.clone(),
                changes,
                Some(ownership),
                launches,
                collect,
            ),
            engine,
            store,
            admission,
            media: None,
            focus: None,
            headless: headless::Runner::default(),
        }
    }

    pub fn engine(&self) -> &Engine {
        &self.engine
    }

    pub fn now_playing(&self) -> media::NowPlaying {
        self.media
            .as_ref()
            .map_or_else(media::NowPlaying::default, media::Monitor::current)
    }

    /// Closes launch admission and releases the data directory after launches resolve
    /// and the writer drains. Dropping the App does the same asynchronously. Call
    /// [`App::shutdown`] to stop running terminals.
    pub async fn close(mut self) -> Result<()> {
        self.close_admission();
        let headless = self
            .headless
            .shutdown(Instant::now() + SHUTDOWN_TIMEOUT)
            .await;
        let focus = match self.focus.take() {
            Some(focus) => focus.close().await,
            None => Ok(()),
        };
        let persistence = self
            .persistence
            .close()
            .await
            .context("Terminal persistence task failed")
            .and_then(|lease| {
                // Both writers have drained. Unlock explicitly because a concurrent
                // fork can still hold the file description until it execs.
                if let Some(lease) = lease
                    && headless.is_ok()
                {
                    lease.unlock().context("Release DevDeck data directory")?;
                }
                Ok(())
            });
        headless.and(focus).and(persistence)
    }

    fn close_admission(&self) {
        self.admission
            .send_modify(|admission| admission.closed = true);
    }

    /// Reads completed history directly from disk. Recovery also loads all of it into the engine.
    pub async fn history_page(&self, after: Option<&Session>) -> Result<Vec<Session>> {
        self.store.history_page(after).await
    }

    /// Renames a session and returns after the new name has committed (or the write
    /// failed). The synchronous [`Engine::rename`] queues the same write without waiting.
    pub async fn rename(&self, id: &str, name: &str) -> Result<()> {
        self.engine.rename_committed(id, name).await
    }

    /// Resolves project paths before admission, then validates and registers
    /// synchronously. An App-owned task handles the initial insert, admission recheck
    /// and start or rejection, even if the caller drops the future.
    pub async fn launch(&self, name: &str, mut launch: Launch) -> Result<Session> {
        ensure!(
            !matches!(launch.kind, SessionKind::Run),
            "Run this profile again from Projects"
        );
        ensure!(
            !matches!(launch.kind, SessionKind::InteractiveAi),
            "Launch this AI CLI again from Projects"
        );
        if let Some(id) = &launch.project_id {
            launch.cwd = self.project_directory(id).await?;
        }
        self.launch_session(name, launch, Default::default()).await
    }

    async fn launch_session(
        &self,
        name: &str,
        launch: Launch,
        environment: RunEnvironment,
    ) -> Result<Session> {
        let mut admitted = false;
        self.admission.send_if_modified(|admission| {
            admitted = !admission.closed;
            admission.pending += usize::from(admitted);
            admitted
        });
        ensure!(admitted, "DevDeck is shutting down");
        let slot = LaunchSlot(Arc::clone(&self.admission));
        let session = self.engine.register(name, launch)?;
        let engine = Arc::clone(&self.engine);
        tokio::spawn(async move {
            let result = resolve_launch(&engine, &slot.0, &session.id, environment).await;
            drop(slot);
            result
        })
        .await
        .context("Launch terminal task failed")?
    }

    pub async fn shutdown(&self) -> Result<()> {
        let deadline = Instant::now() + SHUTDOWN_TIMEOUT;
        let (headless, terminal) = tokio::join!(
            self.headless.shutdown(deadline),
            self.shutdown_before(deadline)
        );
        headless.and(terminal)
    }

    async fn shutdown_before(&self, deadline: Instant) -> Result<()> {
        // No I/O before every live session has been told to stop.
        self.close_admission();
        if let Some(media) = &self.media {
            media.stop();
        }
        self.persistence.set_drain_deadline(deadline);
        let settle_deadline = deadline - FINAL_BATCH_RESERVE;
        self.engine
            .request_shutdown_before(settle_deadline.into_std());
        self.engine.retry_pending_ai_scopes_before(settle_deadline);
        let mut admission = self.admission.subscribe();
        match timeout_at(
            deadline,
            admission.wait_for(|admission| admission.pending == 0),
        )
        .await
        {
            Ok(Ok(_)) => {}
            Ok(Err(error)) => return Err(error).context("Wait for pending terminal launches"),
            Err(_) => {
                self.engine
                    .mark_persistence_degraded(SHUTDOWN_PERSISTENCE_ERROR);
                return Err(anyhow!(SHUTDOWN_PERSISTENCE_ERROR));
            }
        }
        // Keep the existing wait limit for non-AI sessions. AI cleanup shares
        // the cutoff given to its workers, leaving time to commit the batch.
        let other_deadline = deadline.min(Instant::now() + OTHER_SUPERVISOR_TIMEOUT);
        let (other_settled, ai_settled) = tokio::join!(
            timeout_at(other_deadline, self.engine.wait_for_other_supervisors()),
            self.engine.settle_ai_scopes_before(settle_deadline),
        );
        // The final batch queues behind every write already queued and writes the
        // current state of every resolved session.
        let committed = match timeout_at(deadline, async {
            self.engine
                .persist_all(deadline)
                .await?
                .await
                .context("Terminal persistence closed before the final batch")?
        })
        .await
        {
            Ok(committed) => committed,
            Err(_) => {
                self.engine
                    .mark_persistence_degraded(SHUTDOWN_PERSISTENCE_ERROR);
                return Err(anyhow!(SHUTDOWN_PERSISTENCE_ERROR));
            }
        };
        // timeout_at may return the acknowledgement when both futures are ready.
        if Instant::now() >= deadline {
            self.engine
                .mark_persistence_degraded(SHUTDOWN_PERSISTENCE_ERROR);
            return Err(anyhow!(SHUTDOWN_PERSISTENCE_ERROR));
        }
        if let Err(error) = committed {
            let error = error.context("Save final terminal metadata during shutdown");
            return Err(if self.admission.borrow().unrecorded > 0 {
                error.context(
                    "Terminal persistence is degraded: a pending terminal launch could not record its outcome",
                )
            } else {
                error
            });
        }
        // The committed batch holds every launch outcome that failed to save earlier.
        self.admission
            .send_modify(|admission| admission.unrecorded = 0);
        other_settled.context("Some terminal sessions could not be stopped during shutdown")?;
        ai_settled.context("Some AI terminal sessions could not be stopped during shutdown")?;
        ensure!(
            self.engine.unreaped_scopes() == 0,
            "Some terminal process scopes could not be stopped during shutdown"
        );
        Ok(())
    }
}

/// Insert → admission recheck → start or durable rejection. Runs in an App-owned task.
async fn resolve_launch(
    engine: &Engine,
    admission: &watch::Sender<Admission>,
    id: &str,
    environment: RunEnvironment,
) -> Result<Session> {
    if let Err(error) = engine.save(id).await {
        // The insert did not commit; nothing durable needs resolving.
        if admission.borrow().closed {
            engine.reject_registration(id, SHUTDOWN_REJECTION)?;
            return Err(error).context(SHUTDOWN_REJECTION);
        }
        engine.fail_registration(id)?;
        return Err(error).context("Save new terminal");
    }
    if admission.borrow().closed {
        engine.reject_registration(id, SHUTDOWN_REJECTION)?;
        // Record the rejection so recovery never reports a never-spawned shell as Lost.
        if let Err(error) = engine.save(id).await {
            admission.send_modify(|admission| admission.unrecorded += 1);
            return Err(error).context(format!(
                "{SHUTDOWN_REJECTION}; saving the rejected terminal failed"
            ));
        }
        return Err(anyhow!(SHUTDOWN_REJECTION));
    }
    // A shutdown that closes admission after this check still stops the supervisor:
    // this task holds a pending slot, and supervisors observe the shutdown request.
    if let Err(start_error) = engine.start_with_environment(id, environment) {
        // Thread creation and other pre-spawn failures already move the entry to
        // Failed. Acknowledge that state before releasing this launch's lease slot.
        if let Err(save_error) = engine.save(id).await {
            admission.send_modify(|state| state.unrecorded += 1);
            return Err(save_error).context("Save failed terminal launch");
        }
        return Err(start_error);
    }
    engine.session(id)
}

/// The persistence actor: the only writer of terminal metadata after recovery.
mod actor {
    use super::{Admission, SHUTDOWN_PERSISTENCE_ERROR};
    use anyhow::Context;
    use devdeck_persistence::Store;
    use devdeck_terminal::{Engine, LifecycleQueue, LifecycleUpdate, Session};
    use std::{
        fs::File,
        sync::{Arc, OnceLock},
    };
    use tokio::{
        sync::{oneshot, watch},
        task::JoinHandle,
        time::Instant,
    };

    type Launches = (Arc<Engine>, watch::Receiver<Admission>);

    /// Reads the metadata a request will write.
    pub(super) type Collect = fn(&LifecycleUpdate) -> Vec<Session>;

    pub(super) struct Handle {
        /// The first shutdown's deadline. No queued request is submitted after it,
        /// except a final batch whose own deadline has not passed.
        drain_deadline: Arc<OnceLock<Instant>>,
        /// Dropping the sender lets the actor finish launches and drain the queue.
        closing: Option<oneshot::Sender<()>>,
        pub(super) task: JoinHandle<Option<File>>,
    }

    impl Handle {
        pub(super) fn spawn_with(
            store: Store,
            mut changes: LifecycleQueue,
            lease: Option<File>,
            launches: Option<Launches>,
            collect: Collect,
        ) -> Self {
            let (closing_tx, closing) = oneshot::channel::<()>();
            let drain_deadline = Arc::new(OnceLock::<Instant>::new());
            let deadline = Arc::clone(&drain_deadline);
            let task = tokio::spawn(async move {
                let ready_to_close = async {
                    let _ = closing.await;
                    if let Some((engine, mut admission)) = launches {
                        // App closes admission before dropping the sender. The actor
                        // must keep processing requests while launches resolve.
                        let _ = admission.wait_for(|state| state.pending == 0).await;
                        if let Err(error) = engine.wait_for_startups().await {
                            tracing::error!(%error, "Wait for terminal startups");
                            engine.wait_for_supervisors().await;
                        }
                    }
                };
                tokio::pin!(ready_to_close);
                let expired = |update: &LifecycleUpdate| {
                    let now = Instant::now();
                    match update.deadline() {
                        Some(own) => now >= own,
                        None => deadline.get().is_some_and(|at| now >= *at),
                    }
                };
                loop {
                    let update = tokio::select! {
                        biased;
                        _ = &mut ready_to_close, if !changes.is_closed() => {
                            changes.close();
                            continue;
                        }
                        update = changes.recv() => update,
                    };
                    let Some(update) = update else {
                        return lease;
                    };
                    if expired(&update) {
                        update.cancel(SHUTDOWN_PERSISTENCE_ERROR);
                        continue;
                    }
                    let snapshot = tokio::task::spawn_blocking(move || {
                        let sessions = collect(&update);
                        (update, sessions)
                    })
                    .await;
                    let (update, sessions) = match snapshot {
                        Ok(snapshot) => snapshot,
                        Err(error) => {
                            tracing::error!(%error, "Collect terminal metadata");
                            continue;
                        }
                    };
                    // Collecting can wait on session locks; recheck at the submission
                    // boundary so nothing is submitted after the deadline.
                    if expired(&update) {
                        update.cancel(SHUTDOWN_PERSISTENCE_ERROR);
                        continue;
                    }
                    // Always await a submitted write: its COMMIT may succeed even if the
                    // future were dropped, so the outcome is reconciled before the next.
                    let result = store
                        .save_all(&sessions)
                        .await
                        .context("Save terminal metadata");
                    update.complete(result);
                }
            });
            Self {
                drain_deadline,
                closing: Some(closing_tx),
                task,
            }
        }

        pub(super) fn set_drain_deadline(&self, at: Instant) {
            let _ = self.drain_deadline.set(at);
        }

        /// Closes the queue and returns the lease after the actor drains its writes.
        pub(super) async fn close(&mut self) -> Result<Option<File>, tokio::task::JoinError> {
            drop(self.closing.take());
            (&mut self.task).await
        }
    }
}

#[cfg(test)]
fn test_scope_control(root: &Path) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;

    let ctl = root.join("test-scope-control");
    std::fs::write(&ctl, "#!/bin/sh\ncase \"$2\" in show) printf 'ActiveState=active\\nInvocationID=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\\n';; esac\n").unwrap();
    std::fs::set_permissions(&ctl, std::fs::Permissions::from_mode(0o700)).unwrap();
    ctl
}

#[cfg(test)]
mod tests {
    use super::*;
    use devdeck_terminal::SessionState;
    use std::sync::atomic::{AtomicBool, Ordering};

    static COLLECTOR_BLOCKED: AtomicBool = AtomicBool::new(false);

    fn blocked_collect(update: &devdeck_terminal::LifecycleUpdate) -> Vec<Session> {
        let sessions = devdeck_terminal::test_support::collect_while_locked(update, || {
            COLLECTOR_BLOCKED.store(true, Ordering::Release);
            std::thread::sleep(Duration::from_millis(700));
        });
        COLLECTOR_BLOCKED.store(false, Ordering::Release);
        sessions
    }

    /// Releases the data directory once every queued write has drained.
    async fn release(app: Arc<App>) {
        Arc::try_unwrap(app)
            .ok()
            .expect("App is still shared")
            .close()
            .await
            .unwrap();
    }

    pub(super) fn hold_write_lock(path: &Path) -> std::process::Child {
        use std::{
            io::{BufRead, BufReader},
            process::{Command, Stdio},
        };

        // Use the repository's Python runtime to hold a real SQLite write lock
        // without adding SQLx as a dependency of app-core.
        let mut lock = Command::new("python3")
            .args([
                "-c",
                "import sqlite3, sys\nconn = sqlite3.connect(sys.argv[1])\nconn.execute('BEGIN IMMEDIATE')\nprint('locked', flush=True)\nsys.stdin.read()",
            ])
            .arg(path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut ready = String::new();
        BufReader::new(lock.stdout.take().unwrap())
            .read_line(&mut ready)
            .unwrap();
        assert_eq!(ready.trim(), "locked");
        lock
    }

    #[tokio::test]
    async fn shutdown_stops_running_terminal_while_another_launch_waits_on_sqlite() {
        use devdeck_terminal::ScopeManager;
        use std::os::unix::fs::PermissionsExt;

        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("devdeck.sqlite");
        // Run a real PTY without requiring the test environment's systemd user bus.
        let run = root.path().join("run");
        std::fs::write(&run, "#!/bin/sh\nshift 6\nexec \"$@\"\n").unwrap();
        std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o700)).unwrap();
        let (engine, changes) = Engine::with_scope_manager(
            vec![],
            ScopeManager {
                run,
                ctl: super::test_scope_control(root.path()),
            },
        );
        let store = Store::open(&path).await.unwrap();
        let app = Arc::new(App::assemble(
            store,
            Arc::new(engine),
            changes,
            File::open(root.path()).unwrap(),
        ));
        let shell = Launch::shell(root.path().into(), "/bin/sh".into());
        let running = app.launch("running", shell.clone()).await.unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            while app.engine().session(&running.id).unwrap().state != SessionState::Running {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert!(app.engine().has_active_supervisors());

        let mut lock = hold_write_lock(&path);
        let caller = Arc::clone(&app);
        let blocked = tokio::spawn(async move { caller.launch("blocked", shell).await });
        let creating = tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                if let Some(session) = app
                    .engine()
                    .list()
                    .into_iter()
                    .find(|s| s.name == "blocked")
                {
                    break session;
                }
                tokio::task::yield_now().await;
            }
        })
        .await;
        let budget = Duration::from_secs(2);
        let start = Instant::now();
        let shutdown = app.shutdown_before(start + budget).await;
        let elapsed = start.elapsed();
        let pending_at_deadline = !blocked.is_finished();
        let active_at_deadline = app.engine().has_active_supervisors();
        let running_at_deadline = app.engine().session(&running.id).unwrap();

        drop(lock.stdin.take());
        assert!(lock.wait().unwrap().success());
        let error = blocked.await.unwrap().unwrap_err();
        // Reap the fixture even when the regression fails.
        app.engine().stop(&running.id).await.unwrap();
        tokio::time::timeout(Duration::from_secs(3), app.engine().join(&running.id))
            .await
            .unwrap()
            .unwrap();

        assert_eq!(creating.as_ref().unwrap().state, SessionState::Creating);
        assert!(
            pending_at_deadline,
            "SQLite should still be blocking the launch"
        );
        assert!(
            elapsed < budget + Duration::from_millis(250),
            "shutdown took {elapsed:?}"
        );
        assert!(format!("{:#}", shutdown.unwrap_err()).contains("shutdown deadline"));
        assert!(!active_at_deadline);
        assert_eq!(running_at_deadline.state, SessionState::Terminated);
        assert!(
            running_at_deadline
                .error
                .as_deref()
                .is_some_and(|error| error.contains("shutdown deadline")),
            "the latest in-memory lifecycle state must be marked degraded at timeout"
        );
        assert!(
            error
                .to_string()
                .contains("shut down before the terminal launched")
        );
        let rejected = app.engine().session(&creating.unwrap().id).unwrap();
        assert_eq!(rejected.state, SessionState::Failed);
        assert!(rejected.pid.is_none());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn shutdown_deadline_expires_while_snapshot_collector_is_blocked() {
        let root = tempfile::tempdir().unwrap();
        // Only the final batch runs, so no per-session cancellation can supply
        // the degradation message on behalf of the shutdown timeout path.
        let session = exited_session(root.path(), "collector");
        let (engine, changes) = Engine::new(vec![session.clone()]);
        let store = Store::open(&root.path().join("devdeck.sqlite"))
            .await
            .unwrap();
        let app = App::assemble_with(
            store,
            Arc::new(engine),
            changes,
            File::open(root.path()).unwrap(),
            blocked_collect,
        );
        let started = Instant::now();
        let result = app
            .shutdown_before(started + Duration::from_millis(200))
            .await;
        assert!(result.is_err());
        assert!(started.elapsed() < Duration::from_millis(500));
        assert!(COLLECTOR_BLOCKED.load(Ordering::Acquire));
        let current = app.engine().session(&session.id).unwrap();
        assert!(current.error.unwrap().contains(SHUTDOWN_PERSISTENCE_ERROR));
        assert!(app.engine().persistence_snapshots()[0].error.is_none());
        app.shutdown().await.unwrap();
        assert!(app.engine().session(&session.id).unwrap().error.is_none());
        app.close().await.unwrap();
    }

    #[tokio::test]
    async fn shutdown_waits_for_a_pending_launch_to_record_its_rejection() {
        let root = tempfile::tempdir().unwrap();
        let app = Arc::new(App::open(root.path()).await.unwrap());
        let mut lock = hold_write_lock(&root.path().join("devdeck.sqlite"));
        let caller = Arc::clone(&app);
        let shell = Launch::shell(root.path().into(), "/bin/sh".into());
        let pending = tokio::spawn(async move { caller.launch("pending", shell).await });
        let creating = tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                if let Some(session) = app.engine().list().into_iter().next() {
                    break session;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert_eq!(creating.state, SessionState::Creating);

        // Only the launch's initial write is outstanding. Release SQLite while
        // shutdown is running; it must not succeed before that write resolves.
        let caller = Arc::clone(&app);
        let shutdown = tokio::spawn(async move {
            caller
                .shutdown_before(Instant::now() + Duration::from_secs(3))
                .await
        });
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(
            !shutdown.is_finished(),
            "shutdown returned while a launch write was pending"
        );
        drop(lock.stdin.take());
        assert!(lock.wait().unwrap().success());
        shutdown.await.unwrap().unwrap();
        assert!(pending.is_finished());
        let error = pending.await.unwrap().unwrap_err();
        assert!(format!("{error:#}").contains("shut down before the terminal launched"));
        release(app).await;

        let reopened = App::open(root.path()).await.unwrap();
        let saved = reopened.engine().session(&creating.id).unwrap();
        assert_eq!(saved.state, SessionState::Failed);
        assert!(saved.pid.is_none());
    }

    #[tokio::test]
    async fn shutdown_fails_when_a_pending_launch_cannot_save_its_rejection() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("devdeck.sqlite");
        let app = Arc::new(App::open(root.path()).await.unwrap());
        // Reject the later Failed update while still allowing the initial insert.
        let status = std::process::Command::new("python3")
            .args([
                "-c",
                "import sqlite3, sys\nconn = sqlite3.connect(sys.argv[1])\nconn.execute(\"CREATE TRIGGER reject_failed BEFORE UPDATE ON terminal_sessions WHEN NEW.state = 'failed' BEGIN SELECT RAISE(ABORT, 'injected rejection failure'); END\")\nconn.commit()",
            ])
            .arg(&path)
            .status()
            .unwrap();
        assert!(status.success());
        let mut lock = hold_write_lock(&path);
        let caller = Arc::clone(&app);
        let shell = Launch::shell(root.path().into(), "/bin/sh".into());
        let pending = tokio::spawn(async move { caller.launch("pending", shell).await });
        tokio::time::timeout(Duration::from_secs(1), async {
            while app.engine().list().is_empty() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();

        let caller = Arc::clone(&app);
        let shutdown = tokio::spawn(async move {
            caller
                .shutdown_before(Instant::now() + Duration::from_secs(3))
                .await
        });
        tokio::time::sleep(Duration::from_millis(300)).await;
        drop(lock.stdin.take());
        assert!(lock.wait().unwrap().success());
        let error = shutdown.await.unwrap().unwrap_err();
        assert!(
            format!("{error:#}").contains("could not record its outcome"),
            "{error:#}"
        );
        let launch = pending.await.unwrap().unwrap_err();
        assert!(format!("{launch:#}").contains("saving the rejected terminal failed"));
    }

    #[tokio::test]
    async fn shutdown_fails_when_a_terminal_scope_cannot_be_stopped() {
        use devdeck_terminal::ScopeManager;
        use std::os::unix::fs::PermissionsExt;

        let root = tempfile::tempdir().unwrap();
        let run = root.path().join("run");
        std::fs::write(&run, "#!/bin/sh\nshift 6\nexec \"$@\"\n").unwrap();
        std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o700)).unwrap();
        // A user manager that cannot stop scopes.
        let ctl = root.path().join("ctl");
        std::fs::write(
            &ctl,
            "#!/bin/sh\ncase \"$2\" in show) printf 'ActiveState=active\\nInvocationID=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\\n';; esac\n[ \"$2\" = stop ] && { echo 'injected stop failure' >&2; exit 1; }\nexit 0\n",
        )
        .unwrap();
        std::fs::set_permissions(&ctl, std::fs::Permissions::from_mode(0o700)).unwrap();
        let (engine, changes) = Engine::with_scope_manager(vec![], ScopeManager { run, ctl });
        let store = Store::open(&root.path().join("devdeck.sqlite"))
            .await
            .unwrap();
        let app = App::assemble(
            store,
            Arc::new(engine),
            changes,
            File::open(root.path()).unwrap(),
        );
        let shell = Launch::shell(root.path().into(), "/bin/sh".into());
        let session = app.launch("unreaped", shell).await.unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            while app.engine().session(&session.id).unwrap().state != SessionState::Running {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();

        let error = app
            .shutdown_before(Instant::now() + Duration::from_secs(3))
            .await
            .unwrap_err();
        assert!(
            format!("{error:#}").contains("scopes could not be stopped"),
            "{error:#}"
        );
        assert!(!app.engine().has_active_supervisors());
        assert_eq!(app.engine().unreaped_scopes(), 1);
        assert!(app.engine().session(&session.id).unwrap().state.finished());
    }

    #[tokio::test]
    async fn shutdown_fails_when_a_pending_launch_outlives_the_deadline() {
        let root = tempfile::tempdir().unwrap();
        let app = Arc::new(App::open(root.path()).await.unwrap());
        let mut lock = hold_write_lock(&root.path().join("devdeck.sqlite"));
        let caller = Arc::clone(&app);
        let shell = Launch::shell(root.path().into(), "/bin/sh".into());
        let pending = tokio::spawn(async move { caller.launch("pending", shell).await });
        tokio::time::timeout(Duration::from_secs(1), async {
            while app.engine().list().is_empty() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();

        let budget = Duration::from_millis(500);
        let start = Instant::now();
        let shutdown = app.shutdown_before(start + budget).await;
        assert!(start.elapsed() < budget + Duration::from_millis(250));
        assert!(format!("{:#}", shutdown.unwrap_err()).contains("shutdown deadline"));
        assert!(!pending.is_finished());

        drop(lock.stdin.take());
        assert!(lock.wait().unwrap().success());
        pending.await.unwrap().unwrap_err();
    }

    #[tokio::test]
    async fn in_flight_rename_is_acknowledged_after_shutdown_deadline() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("devdeck.sqlite");
        let store = Store::open(&path).await.unwrap();
        let mut session = Session::new(
            "original",
            Launch::shell(root.path().into(), "/bin/sh".into()),
        );
        session.state = SessionState::Exited;
        store.save(&session).await.unwrap();
        let app = Arc::new(App::open(root.path()).await.unwrap());
        let mut lock = hold_write_lock(&path);

        let caller = Arc::clone(&app);
        let id = session.id.clone();
        let rename = tokio::spawn(async move { caller.rename(&id, "committed").await });
        // Let the writer take the rename and block on SQLite before closing admission.
        tokio::time::sleep(Duration::from_millis(100)).await;
        let shutdown = app
            .shutdown_before(Instant::now() + Duration::from_millis(100))
            .await;
        let writer_retained = !app.persistence.task.is_finished();
        let rename_pending = !rename.is_finished();

        drop(lock.stdin.take());
        assert!(lock.wait().unwrap().success());

        assert!(format!("{:#}", shutdown.unwrap_err()).contains("shutdown deadline"));
        assert!(writer_retained, "shutdown dropped the unfinished writer");
        assert!(rename_pending, "rename completed while SQLite was locked");
        rename.await.unwrap().unwrap();
        assert_eq!(app.engine().session(&session.id).unwrap().name, "committed");
        assert_eq!(store.history_page(None).await.unwrap()[0].name, "committed");
        app.shutdown().await.unwrap();
        assert_eq!(store.history_page(None).await.unwrap()[0].name, "committed");
    }

    /// BL-017: a rename acknowledged before the shutdown deadline stays durable when the
    /// final batch misses the deadline behind SQLite, and reopening after lease release sees it.
    #[tokio::test]
    async fn acknowledged_rename_survives_deadline_with_final_write_pending() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("devdeck.sqlite");
        let store = Store::open(&path).await.unwrap();
        let mut session = Session::new(
            "original",
            Launch::shell(root.path().into(), "/bin/sh".into()),
        );
        session.state = SessionState::Exited;
        store.save(&session).await.unwrap();
        drop(store);
        let app = Arc::new(App::open(root.path()).await.unwrap());
        app.rename(&session.id, "acknowledged").await.unwrap();

        // The final batch cannot commit while SQLite is locked, so the deadline passes.
        let mut lock = hold_write_lock(&path);
        let shutdown = app
            .shutdown_before(Instant::now() + Duration::from_millis(200))
            .await;
        assert!(
            shutdown.is_err(),
            "the final batch should miss the deadline"
        );

        drop(lock.stdin.take());
        assert!(lock.wait().unwrap().success());
        release(app).await;

        let reopened = App::open(root.path()).await.unwrap();
        assert_eq!(
            reopened.engine().session(&session.id).unwrap().name,
            "acknowledged"
        );
        reopened.close().await.unwrap();
    }

    #[tokio::test]
    async fn writer_does_not_submit_queued_update_after_drain_deadline() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("devdeck.sqlite");
        let store = Store::open(&path).await.unwrap();
        let (engine, changes) = Engine::new(vec![]);
        let session = engine
            .register(
                "original",
                Launch::shell(root.path().into(), "/bin/sh".into()),
            )
            .unwrap();
        engine
            .reject_registration(&session.id, "test fixture")
            .unwrap();
        let mut writer = actor::Handle::spawn_with(
            store.clone(),
            changes,
            None,
            None,
            LifecycleUpdate::sessions,
        );
        // The lifecycle update queued above is the first submission and runs normally.
        tokio::time::sleep(Duration::from_millis(100)).await;
        let session = engine.session(&session.id).unwrap();
        assert_eq!(store.history_page(None).await.unwrap()[0].name, "original");

        // Expiry is known through the shared deadline before any cancel signal arrives.
        writer.set_drain_deadline(Instant::now());
        let error = engine
            .rename_committed(&session.id, "late")
            .await
            .unwrap_err();
        assert!(format!("{error:#}").contains("shutdown deadline"));
        assert_eq!(store.history_page(None).await.unwrap()[0].name, "original");
        assert!(writer.close().await.is_ok());
    }

    #[tokio::test]
    async fn shutdown_deadline_fails_queued_renames() {
        use std::time::Instant;

        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("devdeck.sqlite");
        let store = Store::open(&path).await.unwrap();
        let (engine, changes) = Engine::new(vec![]);
        let session = engine
            .register(
                "original",
                Launch::shell(root.path().into(), "/bin/sh".into()),
            )
            .unwrap();
        // A lifecycle update takes the first write slot, ahead of both renames.
        engine
            .reject_registration(&session.id, "test fixture")
            .unwrap();
        let session = engine.session(&session.id).unwrap();
        store.save(&session).await.unwrap();

        let mut lock = hold_write_lock(&path);

        let engine = Arc::new(engine);
        let mut callers = Vec::new();
        for name in ["in flight", "queued"] {
            let caller = Arc::clone(&engine);
            let id = session.id.clone();
            callers.push(tokio::spawn(async move {
                caller.rename_committed(&id, name).await
            }));
        }
        let queued = tokio::time::timeout(Duration::from_secs(1), async {
            while changes.len() < 3 {
                tokio::task::yield_now().await;
            }
        })
        .await;
        // The persistence actor starts only after the three writes are queued.
        let app = Arc::new(App::assemble(
            store.clone(),
            engine,
            changes,
            File::open(root.path()).unwrap(),
        ));
        let started = Instant::now();
        let shutdown = app
            .shutdown_before(tokio::time::Instant::now() + Duration::from_millis(300))
            .await;
        let elapsed = started.elapsed();

        // A second shutdown still has a bounded wait while SQLite is locked.
        let started = Instant::now();
        let retry = app
            .shutdown_before(tokio::time::Instant::now() + Duration::from_millis(300))
            .await;
        let retry_elapsed = started.elapsed();

        // Release the write lock before asserting, including when the shutdown failed.
        drop(lock.stdin.take());
        assert!(lock.wait().unwrap().success());

        queued.unwrap();
        assert!(
            elapsed < Duration::from_secs(1),
            "shutdown took {elapsed:?}"
        );
        assert!(format!("{:#}", shutdown.unwrap_err()).contains("shutdown deadline"));
        assert!(
            retry_elapsed < Duration::from_secs(1),
            "retry took {retry_elapsed:?}"
        );
        assert!(format!("{:#}", retry.unwrap_err()).contains("shutdown deadline"));
        for caller in callers {
            let error = caller.await.unwrap().unwrap_err();
            assert!(format!("{error:#}").contains("shutdown deadline"));
        }
        let current = app.engine().session(&session.id).unwrap();
        assert_eq!(current.name, "original");
        assert!(current.error.unwrap().contains("degraded"));
        assert_eq!(store.history_page(None).await.unwrap()[0].name, "original");

        // With the writer finished, the lock now blocks only the final batch.
        app.shutdown().await.unwrap();
        let mut lock = hold_write_lock(&path);
        let started = Instant::now();
        let final_batch = app
            .shutdown_before(tokio::time::Instant::now() + Duration::from_millis(300))
            .await;
        let final_batch_elapsed = started.elapsed();
        drop(lock.stdin.take());
        assert!(lock.wait().unwrap().success());
        assert!(
            final_batch_elapsed < Duration::from_secs(1),
            "final batch took {final_batch_elapsed:?}"
        );
        assert!(format!("{:#}", final_batch.unwrap_err()).contains("shutdown deadline"));
    }

    #[tokio::test]
    async fn rejected_metadata_write_reaches_the_rename_caller() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(&root.path().join("test.sqlite")).await.unwrap();
        let mut session = Session::new(
            "original",
            Launch::shell(root.path().into(), "/bin/sh".into()),
        );
        session.state = SessionState::Exited;
        // Inject a SQLite write failure through the real writer: this timestamp
        // cannot be stored in the STRICT INTEGER column.
        session.created_at = u64::MAX;
        let (engine, changes) = Engine::new(vec![session.clone()]);
        let mut writer = actor::Handle::spawn_with(
            store.clone(),
            changes,
            None,
            None,
            LifecycleUpdate::sessions,
        );
        let error = engine
            .rename_committed(&session.id, "rejected")
            .await
            .unwrap_err();
        assert!(format!("{error:#}").contains("cannot store REAL value"));
        assert_eq!(engine.session(&session.id).unwrap().name, "original");
        assert!(store.recover().await.unwrap().is_empty());
        writer.close().await.unwrap();
    }

    /// Regression 1: a rename acknowledged while the final batch of a later shutdown is
    /// waiting on SQLite must survive reopening. The session is a launch that shutdown
    /// rejected, so its rejection, the rename and the final batch all touch one row.
    #[tokio::test]
    async fn acknowledged_rename_of_a_rejected_launch_survives_the_final_batch() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("devdeck.sqlite");
        let app = Arc::new(App::open(root.path()).await.unwrap());
        let shell = Launch::shell(root.path().into(), "/bin/sh".into());

        // Shutdown closes admission while the launch's insert waits on SQLite.
        let mut lock = hold_write_lock(&path);
        let caller = Arc::clone(&app);
        let pending = tokio::spawn(async move { caller.launch("rejected", shell).await });
        let id = tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                if let Some(session) = app.engine().list().into_iter().next() {
                    break session.id;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let caller = Arc::clone(&app);
        let mut first = Box::pin(async move {
            caller
                .shutdown_before(Instant::now() + Duration::from_secs(5))
                .await
        });
        tokio::select! {
            biased;
            result = &mut first => panic!("Shutdown finished with the insert locked: {result:?}"),
            () = std::future::ready(()) => {}
        }
        assert!(app.admission.borrow().closed);
        drop(lock.stdin.take());
        assert!(lock.wait().unwrap().success());
        first.await.unwrap();
        let error = pending.await.unwrap().unwrap_err();
        assert!(format!("{error:#}").contains("shut down before the terminal launched"));
        assert_eq!(
            app.engine().session(&id).unwrap().state,
            SessionState::Failed
        );

        // Queue the rename and then the final batch while SQLite is locked.
        // The FIFO batch must use the state committed by the preceding rename.
        let mut lock = hold_write_lock(&path);
        let caller = Arc::clone(&app);
        let renamed = id.clone();
        let mut rename = Box::pin(async move { caller.rename(&renamed, "acknowledged").await });
        tokio::select! {
            biased;
            result = &mut rename => panic!("Rename finished with SQLite locked: {result:?}"),
            () = std::future::ready(()) => {}
        }
        let caller = Arc::clone(&app);
        let mut second = Box::pin(async move {
            caller
                .shutdown_before(Instant::now() + Duration::from_secs(6))
                .await
        });
        tokio::select! {
            biased;
            result = &mut second => panic!("Shutdown finished with SQLite locked: {result:?}"),
            () = std::future::ready(()) => {}
        }
        drop(lock.stdin.take());
        assert!(lock.wait().unwrap().success());
        rename.await.unwrap();
        second.await.unwrap();
        release(app).await;

        let reopened = App::open(root.path()).await.unwrap();
        let saved = reopened.engine().session(&id).unwrap();
        assert_eq!(saved.name, "acknowledged");
        assert_eq!(saved.state, SessionState::Failed);
    }

    #[tokio::test]
    async fn close_releases_lease_with_an_inherited_descriptor_still_open() {
        let root = tempfile::tempdir().unwrap();
        let ownership = File::create(root.path().join("instance.lock")).unwrap();
        ownership.try_lock().unwrap();
        // A concurrent fork inherits the open file description until exec.
        let inherited = ownership.try_clone().unwrap();
        let store = Store::open(&root.path().join("devdeck.sqlite"))
            .await
            .unwrap();
        let (engine, changes) = Engine::new(Vec::new());
        let app = App::assemble(store, Arc::new(engine), changes, ownership);

        assert!(App::open(root.path()).await.is_err());
        app.close().await.unwrap();
        let reopened = App::open(root.path()).await.unwrap();
        drop(inherited);
        reopened.close().await.unwrap();
    }

    /// Regression 2: dropping a launch future while its insert waits on SQLite leaves no
    /// unresolved registration, no leaked slot and no failure in a later shutdown.
    #[tokio::test]
    async fn dropped_launch_resolves_and_later_shutdown_succeeds() {
        use devdeck_terminal::ScopeManager;
        use std::os::unix::fs::PermissionsExt;

        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("devdeck.sqlite");
        let run = root.path().join("run");
        std::fs::write(&run, "#!/bin/sh\nshift 6\nexec \"$@\"\n").unwrap();
        std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o700)).unwrap();
        let (engine, changes) = Engine::with_scope_manager(
            vec![],
            ScopeManager {
                run,
                ctl: super::test_scope_control(root.path()),
            },
        );
        let store = Store::open(&path).await.unwrap();
        let app = App::assemble(
            store,
            Arc::new(engine),
            changes,
            File::open(root.path()).unwrap(),
        );
        let shell = Launch::shell(root.path().into(), "/bin/sh".into());

        let mut lock = hold_write_lock(&path);
        let abandoned = tokio::time::timeout(
            Duration::from_millis(200),
            app.launch("dropped", shell.clone()),
        )
        .await;
        assert!(abandoned.is_err(), "the launch should still wait on SQLite");
        let dropped = app.engine().list().into_iter().next().unwrap();
        assert_eq!(dropped.state, SessionState::Creating);
        assert_eq!(app.admission.borrow().pending, 1);

        drop(lock.stdin.take());
        assert!(lock.wait().unwrap().success());
        tokio::time::timeout(Duration::from_secs(3), async {
            while app.engine().session(&dropped.id).unwrap().state != SessionState::Running {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the abandoned launch never resolved");
        assert_eq!(app.admission.borrow().pending, 0);

        let unrelated = app.launch("unrelated", shell).await.unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            while app.engine().session(&unrelated.id).unwrap().state != SessionState::Running {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        app.shutdown().await.unwrap();
        assert!(
            app.engine()
                .list()
                .iter()
                .all(|session| session.state.finished())
        );
        // Frozen A2: wait for lease release before reopening.
        app.close().await.unwrap();

        let reopened = App::open(root.path()).await.unwrap();
        for (id, name) in [(&dropped.id, "dropped"), (&unrelated.id, "unrelated")] {
            let saved = reopened.engine().session(id).unwrap();
            assert_eq!(saved.name, name);
            assert_eq!(saved.state, SessionState::Terminated, "{name}");
        }
    }

    #[tokio::test]
    async fn unspawned_failed_launch_survives_successful_shutdown() {
        use devdeck_terminal::ScopeManager;

        let root = tempfile::tempdir().unwrap();
        let (engine, changes) = Engine::with_scope_manager(
            Vec::new(),
            ScopeManager {
                run: "/bin/false".into(),
                ctl: root.path().join("missing-systemctl"),
            },
        );
        let store = Store::open(&root.path().join("devdeck.sqlite"))
            .await
            .unwrap();
        let app = App::assemble(
            store,
            Arc::new(engine),
            changes,
            File::open(root.path()).unwrap(),
        );
        let session = app
            .launch(
                "unspawned",
                Launch::shell(root.path().into(), "/bin/sh".into()),
            )
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(2), app.engine().wait_for_supervisors())
            .await
            .unwrap();
        assert_eq!(
            app.engine().session(&session.id).unwrap().state,
            SessionState::Failed
        );
        app.shutdown().await.unwrap();
        app.close().await.unwrap();

        let reopened = App::open(root.path()).await.unwrap();
        assert_eq!(
            reopened.engine().session(&session.id).unwrap().state,
            SessionState::Failed
        );
        reopened.close().await.unwrap();
    }

    #[tokio::test]
    async fn shutdown_commits_final_snapshot_after_three_second_shell_supervisor_timeout() {
        use devdeck_terminal::{ScopeManager, test_support};
        use std::os::unix::fs::PermissionsExt;

        static COLLECTING: AtomicBool = AtomicBool::new(false);
        static RELEASE: AtomicBool = AtomicBool::new(false);
        let root = tempfile::tempdir().unwrap();
        let run = root.path().join("run");
        std::fs::write(&run, "#!/bin/sh\nshift 6\nexec \"$@\"\n").unwrap();
        std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o700)).unwrap();
        let snapshot = exited_session(root.path(), "final snapshot only");
        let (mut engine, changes) = Engine::with_scope_manager(
            vec![snapshot.clone()],
            ScopeManager {
                run,
                ctl: super::test_scope_control(root.path()),
            },
        );
        test_support::check_child_collection(&mut engine, |child| {
            COLLECTING.store(true, Ordering::Release);
            let deadline = std::time::Instant::now() + Duration::from_secs(8);
            while !RELEASE.load(Ordering::Acquire) && std::time::Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            child.try_wait()
        });
        let store = Store::open(&root.path().join("devdeck.sqlite"))
            .await
            .unwrap();
        let app = App::assemble(
            store.clone(),
            Arc::new(engine),
            changes,
            File::open(root.path()).unwrap(),
        );
        assert!(store.history_page(None).await.unwrap().is_empty());
        let mut launch = Launch::shell(root.path().into(), "/bin/sh".into());
        launch.args = vec![
            "-c".into(),
            "trap '' HUP; printf 'ready\\n'; read -r reply".into(),
        ];
        let shell = app.launch("stalled shell", launch).await.unwrap();
        let engine = Arc::clone(&app.engine);
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let output = engine.read(&shell.id, 0).await.unwrap();
                if output.bytes == b"ready\r\n" {
                    break;
                }
                assert!(!output.finished);
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();

        let started = Instant::now();
        let shutdown = app.shutdown().await;
        let committed = store.history_page(None).await;
        let close = app.close().await;
        let elapsed = started.elapsed();
        let still_active = engine.has_active_supervisors();
        RELEASE.store(true, Ordering::Release);
        engine.join(&shell.id).await.unwrap();

        close.unwrap();
        assert!(COLLECTING.load(Ordering::Acquire));
        assert!(still_active);
        assert!(
            elapsed >= Duration::from_secs(3) && elapsed < Duration::from_millis(3750),
            "{elapsed:?}"
        );
        let error = format!("{:#}", shutdown.unwrap_err());
        assert!(
            error.contains("Some terminal sessions could not be stopped"),
            "{error}"
        );
        assert!(committed.unwrap().iter().any(|row| row.id == snapshot.id));
    }

    #[tokio::test]
    async fn supervisor_spawn_failure_needs_the_final_shutdown_batch() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("devdeck.sqlite");
        let store = Store::open(&path).await.unwrap();
        let sql = |script: &str| {
            let status = std::process::Command::new("python3")
                .args(["-c", script])
                .arg(&path)
                .status()
                .unwrap();
            assert!(status.success());
        };
        sql(concat!(
            "import sqlite3, sys\nwith sqlite3.connect(sys.argv[1]) as db:\n",
            "    db.execute(\"CREATE TRIGGER reject_failed BEFORE UPDATE ON terminal_sessions ",
            "WHEN NEW.state = 'failed' BEGIN SELECT RAISE(ABORT, 'injected outcome failure'); END\")\n",
        ));
        let (mut engine, changes) = Engine::new(Vec::new());
        devdeck_terminal::test_support::fail_supervisor_spawn(&mut engine);
        let app = App::assemble(
            store,
            Arc::new(engine),
            changes,
            File::open(root.path()).unwrap(),
        );
        let launch = app
            .launch(
                "cannot spawn",
                Launch::shell(root.path().into(), "/bin/sh".into()),
            )
            .await
            .unwrap_err();
        assert!(format!("{launch:#}").contains("Save failed terminal launch"));
        assert!(format!("{launch:#}").contains("injected outcome failure"));
        assert_eq!(app.admission.borrow().unrecorded, 1);
        assert!(!app.engine().has_active_supervisors());
        let failed = app.engine().list().pop().unwrap();
        assert_eq!(failed.state, SessionState::Failed);
        assert!(failed.pid.is_none());
        assert!(
            failed
                .error
                .unwrap()
                .contains("injected supervisor spawn failure")
        );

        // The failed acknowledgement is ordered after both lifecycle transitions.
        // Unblock SQLite only now, so the final batch must fix the interrupted row.
        sql(concat!(
            "import sqlite3, sys\nwith sqlite3.connect(sys.argv[1]) as db:\n",
            "    rows = db.execute('SELECT state FROM terminal_sessions').fetchall()\n",
            "    assert rows in [[('creating',)], [('starting',)]], rows\n",
            "    db.execute('DROP TRIGGER reject_failed')\n",
        ));
        app.shutdown().await.unwrap();
        app.close().await.unwrap();
        let reopened = App::open(root.path()).await.unwrap();
        let recovered = reopened.engine().session(&failed.id).unwrap();
        assert_eq!(recovered.state, SessionState::Failed);
        assert!(recovered.pid.is_none());
        reopened.close().await.unwrap();
    }

    /// Regression 4: the synchronous Engine::rename used by the desktop never waits for
    /// SQLite; App::rename returns only after the commit.
    #[tokio::test]
    async fn sync_rename_queues_without_waiting_and_app_rename_waits_for_commit() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("devdeck.sqlite");
        let store = Store::open(&path).await.unwrap();
        let mut session = Session::new(
            "original",
            Launch::shell(root.path().into(), "/bin/sh".into()),
        );
        session.state = SessionState::Exited;
        store.save(&session).await.unwrap();
        let app = Arc::new(App::open(root.path()).await.unwrap());
        let mut lock = hold_write_lock(&path);

        let caller = Arc::clone(&app);
        let id = session.id.clone();
        let started = std::time::Instant::now();
        tokio::task::spawn_blocking(move || caller.engine().rename(&id, "queued"))
            .await
            .unwrap()
            .unwrap();
        let sync_elapsed = started.elapsed();
        let before_commit = app.engine().session(&session.id).unwrap().name;

        let caller = Arc::clone(&app);
        let id = session.id.clone();
        let acknowledged = tokio::spawn(async move { caller.rename(&id, "acknowledged").await });
        tokio::time::sleep(Duration::from_millis(300)).await;
        let waited = !acknowledged.is_finished();
        drop(lock.stdin.take());
        assert!(lock.wait().unwrap().success());

        assert!(
            sync_elapsed < Duration::from_millis(250),
            "rename took {sync_elapsed:?}"
        );
        assert_eq!(before_commit, "original", "name visible before commit");
        assert!(waited, "App::rename returned while SQLite was locked");
        acknowledged.await.unwrap().unwrap();
        assert_eq!(
            app.engine().session(&session.id).unwrap().name,
            "acknowledged"
        );
        assert_eq!(
            store.history_page(None).await.unwrap()[0].name,
            "acknowledged"
        );
    }

    fn exited_session(root: &Path, name: &str) -> Session {
        let mut session = Session::new(name, Launch::shell(root.into(), "/bin/sh".into()));
        session.state = SessionState::Exited;
        session
    }

    /// Repair A: dropping the App keeps the data directory owned until the actor can no
    /// longer commit, so a second owner never loads a record an old write then overwrites.
    #[tokio::test]
    async fn dropped_app_keeps_ownership_until_its_pending_write_commits() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("devdeck.sqlite");
        let session = exited_session(root.path(), "original");
        Store::open(&path)
            .await
            .unwrap()
            .save(&session)
            .await
            .unwrap();
        let app = App::open(root.path()).await.unwrap();

        let mut lock = hold_write_lock(&path);
        app.engine().rename(&session.id, "pending").unwrap();
        drop(app);
        tokio::time::sleep(Duration::from_millis(200)).await;
        let error = App::open(root.path())
            .await
            .err()
            .expect("reopened during a write");
        assert!(format!("{error:#}").contains("already owns"), "{error:#}");

        drop(lock.stdin.take());
        assert!(lock.wait().unwrap().success());
        let reopened = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Ok(app) = App::open(root.path()).await {
                    break app;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("ownership was never released");
        assert_eq!(
            reopened.engine().session(&session.id).unwrap().name,
            "pending"
        );
    }

    #[tokio::test]
    async fn close_and_drop_reject_cancelled_launch_before_releasing_lease() {
        use devdeck_terminal::ScopeManager;
        use std::os::unix::fs::PermissionsExt;

        for explicit_close in [true, false] {
            let root = tempfile::tempdir().unwrap();
            let path = root.path().join("devdeck.sqlite");
            let run = root.path().join("run");
            let marker = root.path().join("spawned");
            std::fs::write(&run, "#!/bin/sh\n: > spawned\nexit 0\n").unwrap();
            std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o700)).unwrap();
            let ownership = File::create(root.path().join("instance.lock")).unwrap();
            ownership.try_lock().unwrap();
            let store = Store::open(&path).await.unwrap();
            let (engine, changes) = Engine::with_scope_manager(
                vec![],
                ScopeManager {
                    run,
                    ctl: super::test_scope_control(root.path()),
                },
            );
            let app = App::assemble(store, Arc::new(engine), changes, ownership);
            let engine = Arc::clone(&app.engine);
            let mut lock = hold_write_lock(&path);

            let launch = Launch::shell(root.path().into(), "/bin/sh".into());
            assert!(
                tokio::time::timeout(Duration::from_millis(200), app.launch("cancelled", launch))
                    .await
                    .is_err()
            );
            let id = engine.list().pop().unwrap().id;
            assert_eq!(engine.session(&id).unwrap().state, SessionState::Creating);
            let closing = if explicit_close {
                Some(tokio::spawn(app.close()))
            } else {
                drop(app);
                None
            };
            tokio::task::yield_now().await;
            assert!(
                App::open(root.path()).await.is_err(),
                "insert still owns the lease"
            );
            drop(lock.stdin.take());
            assert!(lock.wait().unwrap().success());
            if let Some(closing) = closing {
                closing.await.unwrap().unwrap();
            }

            let reopened = tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    if let Ok(app) = App::open(root.path()).await {
                        break app;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            assert_eq!(
                reopened.engine().session(&id).unwrap().state,
                SessionState::Failed
            );
            assert!(!engine.has_active_supervisors());
            assert!(!marker.exists());
        }
    }

    #[tokio::test]
    async fn lease_stays_held_while_admitted_supervisor_is_before_child_spawn() {
        use devdeck_terminal::ScopeManager;
        use std::os::unix::fs::PermissionsExt;

        let root = tempfile::tempdir().unwrap();
        let entered = root.path().join("manager-entered");
        let proceed = root.path().join("manager-proceed");
        let spawned = root.path().join("child-spawned");
        let ctl = root.path().join("ctl");
        std::fs::write(
            &ctl,
            format!(
                "#!/bin/sh\nif [ \"$*\" = \"--user show-environment\" ]; then : > '{}'; while [ ! -e '{}' ]; do sleep 0.01; done; exit 0; fi\ncase \"$2\" in show) while [ ! -e '{}' ]; do sleep 0.01; done; printf 'ActiveState=active\\nInvocationID=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\\n';; esac\nexit 0\n",
                entered.display(),
                proceed.display(),
                spawned.display(),
            ),
        )
        .unwrap();
        std::fs::set_permissions(&ctl, std::fs::Permissions::from_mode(0o700)).unwrap();
        let run = root.path().join("run");
        std::fs::write(
            &run,
            format!(
                "#!/bin/sh\n: > '{}'\nshift 6\nexec \"$@\"\n",
                spawned.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o700)).unwrap();
        let store = Store::open(&root.path().join("devdeck.sqlite"))
            .await
            .unwrap();
        let (engine, changes) = Engine::with_scope_manager(Vec::new(), ScopeManager { run, ctl });
        let ownership = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(root.path().join("instance.lock"))
            .unwrap();
        ownership.try_lock().unwrap();
        let app = App::assemble(store, Arc::new(engine), changes, ownership);
        let engine = Arc::clone(&app.engine);
        let session = app
            .launch(
                "admitted",
                Launch::shell(root.path().into(), "/bin/true".into()),
            )
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            while !entered.exists() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert_eq!(
            engine.session(&session.id).unwrap().state,
            SessionState::Starting
        );
        assert!(
            !spawned.exists(),
            "the manager gate should precede child spawn"
        );

        let mut close = Box::pin(app.close());
        // The actor reaches its startup wait and stays there while the gated supervisor
        // has not spawned. Close must remain pending for that whole window.
        if let Ok(result) = tokio::time::timeout(Duration::from_millis(200), &mut close).await {
            panic!("Close finished before spawn: {result:?}");
        }
        assert!(App::open(root.path()).await.is_err());
        std::fs::write(&proceed, "go").unwrap();
        close.await.unwrap();
        // The scope fixture confirms activation only after the launcher runs.
        let started = engine.session(&session.id).unwrap();
        assert!(
            started.pid.is_some() && started.state != SessionState::Starting,
            "the admitted child was not started before lease release"
        );
        tokio::time::timeout(Duration::from_secs(2), async {
            while !spawned.exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the admitted child never ran");

        let reopened = App::open(root.path()).await.unwrap();
        assert!(
            reopened
                .engine()
                .session(&session.id)
                .unwrap()
                .state
                .finished()
        );
        reopened.close().await.unwrap();
    }

    #[tokio::test]
    async fn shutdown_deadline_wins_when_late_commit_ack_is_already_ready() {
        use std::{
            future::{Future, poll_fn},
            task::Poll,
        };

        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("devdeck.sqlite");
        let store = Store::open(&path).await.unwrap();
        let session = exited_session(root.path(), "final batch only");
        let (engine, changes) = Engine::new(vec![session]);
        let app = App::assemble(
            store.clone(),
            Arc::new(engine),
            changes,
            File::open(root.path()).unwrap(),
        );
        let mut lock = hold_write_lock(&path);
        let deadline = Instant::now() + Duration::from_millis(400);
        let mut shutdown = std::pin::pin!(app.shutdown_before(deadline));
        poll_fn(|cx| {
            assert!(shutdown.as_mut().poll(cx).is_pending());
            Poll::Ready(())
        })
        .await;

        // Do not poll shutdown again until both its timer and its real SQLite
        // acknowledgement can be ready. Only the final batch can insert this row.
        tokio::time::sleep_until(deadline).await;
        drop(lock.stdin.take());
        assert!(lock.wait().unwrap().success());
        tokio::time::timeout(Duration::from_secs(3), async {
            while store.history_page(None).await.unwrap().is_empty() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        // An acknowledged write behind the batch proves the actor sent its result.
        app.engine()
            .save(&app.engine().list()[0].id)
            .await
            .unwrap_err();
        assert!(format!("{:#}", shutdown.await.unwrap_err()).contains("shutdown deadline"));
        assert_eq!(store.history_page(None).await.unwrap().len(), 1);
    }

    #[test]
    fn terminal_cleanup_fixtures_do_not_signal_numeric_pids() {
        // Whitespace-insensitive, and any path whose program name is `kill`.
        let compact: String = include_str!("lib.rs")
            .chars()
            .filter(|ch| !ch.is_whitespace())
            .collect();
        assert!(!compact.contains(concat!("libc::", "kill(")));
        let opener = concat!("Command::new(", "\"");
        for (start, _) in compact.match_indices(opener) {
            let program = compact[start + opener.len()..]
                .split('"')
                .next()
                .unwrap_or_default();
            assert_ne!(program.rsplit('/').next(), Some("kill"), "{program}");
        }
    }

    /// Repair B: a deadline that passes while the actor collects a request's snapshot
    /// (for example on a contended session lock) stops the submission.
    #[tokio::test]
    async fn writer_rechecks_the_deadline_after_collecting_a_snapshot() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(&root.path().join("devdeck.sqlite"))
            .await
            .unwrap();
        let session = exited_session(root.path(), "original");
        store.save(&session).await.unwrap();
        let (engine, changes) = Engine::new(vec![session.clone()]);
        fn slow_collect(update: &devdeck_terminal::LifecycleUpdate) -> Vec<Session> {
            std::thread::sleep(Duration::from_millis(300));
            update.sessions()
        }
        let mut writer =
            actor::Handle::spawn_with(store.clone(), changes, None, None, slow_collect);
        writer.set_drain_deadline(Instant::now() + Duration::from_millis(100));

        let error = engine
            .rename_committed(&session.id, "late")
            .await
            .unwrap_err();
        assert!(
            format!("{error:#}").contains("shutdown deadline"),
            "{error:#}"
        );
        assert_eq!(store.history_page(None).await.unwrap()[0].name, "original");
        assert!(writer.close().await.is_ok());
    }

    /// Repair C: the writer retries an exit the full queue could not accept, so
    /// reopening without a final shutdown batch still recovers the exit.
    #[tokio::test]
    async fn exit_deferred_by_a_full_queue_is_saved_without_a_final_batch() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("devdeck.sqlite");
        let history = exited_session(root.path(), "history");
        Store::open(&path)
            .await
            .unwrap()
            .save(&history)
            .await
            .unwrap();
        use devdeck_terminal::ScopeManager;
        use std::os::unix::fs::PermissionsExt;
        let run = root.path().join("run");
        std::fs::write(&run, "#!/bin/sh\nshift 6\nexec \"$@\"\n").unwrap();
        std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o700)).unwrap();
        let store = Store::open(&path).await.unwrap();
        let recovered = store.recover().await.unwrap();
        let (engine, changes) = Engine::with_scope_manager(
            recovered,
            ScopeManager {
                run,
                ctl: super::test_scope_control(root.path()),
            },
        );
        let app = App::assemble(
            store,
            Arc::new(engine),
            changes,
            File::open(root.path()).unwrap(),
        );
        let shell = Launch::shell(root.path().into(), "/bin/sh".into());
        let session = app.launch("exits", shell).await.unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            while app.engine().session(&session.id).unwrap().state != SessionState::Running {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();

        // Keep the runtime available to commit the Running write while the
        // fixture waits to acquire its lock, before filling the queue.
        let mut lock = tokio::task::spawn_blocking(move || hold_write_lock(&path))
            .await
            .unwrap();
        let fill = |round: usize| {
            (0..256).any(|index| {
                app.engine()
                    .rename(&history.id, &format!("name {round}.{index}"))
                    .is_err_and(|error| error.to_string().contains("queue is full"))
            })
        };
        assert!(fill(0), "the queue never filled");
        // The actor takes one request and then waits on SQLite; fill its slot too.
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(fill(1), "the queue never filled");
        app.engine()
            .input(&session.id, b"exit 7\n".to_vec())
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(3), async {
            while !app.engine().session(&session.id).unwrap().state.finished() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let deferred = app.engine().session(&session.id).unwrap();
        assert!(deferred.error.unwrap().contains("queue is full"));

        drop(lock.stdin.take());
        assert!(lock.wait().unwrap().success());
        // No shutdown: only queued and deferred writes reach SQLite.
        app.close().await.unwrap();
        let reopened = App::open(root.path()).await.unwrap();
        let saved = reopened.engine().session(&session.id).unwrap();
        assert_eq!(
            (saved.state, saved.exit_code),
            (SessionState::Exited, Some(7))
        );
    }

    #[tokio::test]
    async fn deferred_exit_commits_under_continuous_renames_without_a_final_batch() {
        use devdeck_terminal::ScopeManager;
        use std::os::unix::fs::PermissionsExt;

        let root = tempfile::tempdir().unwrap();
        let run = root.path().join("run");
        std::fs::write(&run, "#!/bin/sh\nshift 6\nexec \"$@\"\n").unwrap();
        std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o700)).unwrap();
        let history = exited_session(root.path(), "history");
        let (engine, mut changes) = Engine::with_scope_manager(
            vec![history.clone()],
            ScopeManager {
                run,
                ctl: super::test_scope_control(root.path()),
            },
        );
        let store = Store::open(&root.path().join("devdeck.sqlite"))
            .await
            .unwrap();
        store.save(&history).await.unwrap();
        let launch = Launch::shell(root.path().into(), "/bin/sh".into());
        let session = engine
            .register("exit under pressure", launch.clone())
            .unwrap();
        store.save(&session).await.unwrap();
        engine.start(&session.id).unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            while engine.session(&session.id).unwrap().state != SessionState::Running {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        while let Ok(update) = changes.try_recv() {
            store.save_all(&update.sessions()).await.unwrap();
            update.complete(Ok(()));
        }

        for _ in 0..128 {
            engine.rename(&history.id, "queued rename").unwrap();
        }
        assert!(engine.rename(&history.id, "queue full").is_err());
        engine
            .input(&session.id, b"exit 7\n".to_vec())
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(2), engine.join(&session.id))
            .await
            .unwrap()
            .unwrap();
        let exited = engine.session(&session.id).unwrap();
        assert_eq!(exited.state, SessionState::Exited);
        assert!(exited.error.unwrap().contains("queue is full"));

        const LIVE_LIMIT: usize = 32;
        for _ in 1..LIVE_LIMIT {
            let other = engine
                .register("deferred rejection", launch.clone())
                .unwrap();
            engine.reject_registration(&other.id, "injected").unwrap();
        }
        assert!(
            engine
                .register("would exceed deferred capacity", launch.clone())
                .is_err()
        );

        // Drive the writer one request at a time, refilling the rename queue after
        // each dequeue so it never empties or relies on close to service the exit.
        let mut saved_exit = false;
        for _ in 0..(128 + LIVE_LIMIT) {
            let update = changes.recv().await.unwrap();
            let sessions = update.sessions();
            let _ = engine.rename(&history.id, "continuous rename");
            store.save_all(&sessions).await.unwrap();
            update.complete(Ok(()));
            saved_exit |= sessions.iter().any(|current| current.id == session.id);
        }
        assert!(
            saved_exit,
            "the exit starved while renames kept the queue full"
        );
        assert!(engine.register("deferred slots released", launch).is_ok());
        drop(changes);
        drop(engine);
        drop(store);

        let reopened = App::open(root.path()).await.unwrap();
        let saved = reopened.engine().session(&session.id).unwrap();
        assert_eq!(
            (saved.state, saved.exit_code),
            (SessionState::Exited, Some(7))
        );
    }

    #[tokio::test]
    async fn exit_deferred_during_running_write_is_retried_after_acknowledgement() {
        use devdeck_terminal::ScopeManager;
        use std::os::unix::fs::PermissionsExt;

        let root = tempfile::tempdir().unwrap();
        let run = root.path().join("run");
        std::fs::write(&run, "#!/bin/sh\nshift 6\nexec \"$@\"\n").unwrap();
        std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o700)).unwrap();
        let history = exited_session(root.path(), "history");
        let (engine, mut changes) = Engine::with_scope_manager(
            vec![history.clone()],
            ScopeManager {
                run,
                ctl: super::test_scope_control(root.path()),
            },
        );
        let store = Store::open(&root.path().join("devdeck.sqlite"))
            .await
            .unwrap();
        store.save(&history).await.unwrap();
        let session = engine
            .register(
                "exits during retry",
                Launch::shell(root.path().into(), "/bin/sh".into()),
            )
            .unwrap();
        store.save(&session).await.unwrap();

        let fill = || {
            for _ in 0..128 {
                engine.rename(&history.id, "queued rename").unwrap();
            }
            assert!(engine.rename(&history.id, "queue full").is_err());
        };
        fill();
        engine.start(&session.id).unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            while engine.session(&session.id).unwrap().state != SessionState::Running {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        for _ in 0..128 {
            let update = changes.recv().await.unwrap();
            let sessions = update.sessions();
            assert_eq!(sessions[0].id, history.id);
            store.save_all(&sessions).await.unwrap();
            update.complete(Ok(()));
        }
        let retry = changes.recv().await.unwrap();
        let running = retry.sessions();
        assert_eq!(running[0].id, session.id);
        assert_eq!(running[0].state, SessionState::Running);

        fill();
        engine
            .input(&session.id, b"exit 7\n".to_vec())
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(2), engine.join(&session.id))
            .await
            .unwrap()
            .unwrap();
        let exited = engine.session(&session.id).unwrap();
        assert_eq!(exited.state, SessionState::Exited);
        assert!(exited.error.unwrap().contains("queue is full"));
        // Also exercise close while the old snapshot is in flight. The newer
        // exit was deferred before close and must still drain.
        changes.close();
        store.save_all(&running).await.unwrap();
        retry.complete(Ok(()));
        assert!(engine.session(&session.id).unwrap().error.is_some());
        assert_eq!(changes.len(), 129);

        while let Some(update) = changes.recv().await {
            store.save_all(&update.sessions()).await.unwrap();
            update.complete(Ok(()));
        }
        assert!(engine.session(&session.id).unwrap().error.is_none());
        drop(store);
        let reopened = App::open(root.path()).await.unwrap();
        let saved = reopened.engine().session(&session.id).unwrap();
        assert_eq!(
            (saved.state, saved.exit_code),
            (SessionState::Exited, Some(7))
        );
    }

    /// Repair D: when the graceful SIGHUP fails during shutdown, the supervisor still
    /// kills and collects its direct child before fallback scope cleanup counts.
    #[tokio::test]
    async fn failed_graceful_stop_collects_the_child_before_scope_cleanup() {
        use devdeck_terminal::ScopeManager;
        use std::os::unix::fs::PermissionsExt;

        let root = tempfile::tempdir().unwrap();
        let run = root.path().join("run");
        std::fs::write(&run, "#!/bin/sh\nshift 6\nexec \"$@\"\n").unwrap();
        std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o700)).unwrap();
        // A user manager whose SIGHUP delivery fails; every other request succeeds
        // without touching the process, as for a scope that is already gone.
        let ctl = root.path().join("ctl");
        std::fs::write(
            &ctl,
            "#!/bin/sh\ncase \"$2\" in show) printf 'ActiveState=active\\nInvocationID=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\\n';; esac\ncase \"$*\" in *SIGHUP*) echo 'injected SIGHUP failure' >&2; exit 1;; esac\nexit 0\n",
        )
        .unwrap();
        std::fs::set_permissions(&ctl, std::fs::Permissions::from_mode(0o700)).unwrap();
        let (engine, changes) = Engine::with_scope_manager(vec![], ScopeManager { run, ctl });
        let store = Store::open(&root.path().join("devdeck.sqlite"))
            .await
            .unwrap();
        let app = App::assemble(
            store,
            Arc::new(engine),
            changes,
            File::open(root.path()).unwrap(),
        );
        let mut launch = Launch::shell(root.path().into(), "/bin/sleep".into());
        launch.args = vec!["8".into()];
        let session = app.launch("child", launch).await.unwrap();
        let pid = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let current = app.engine().session(&session.id).unwrap();
                if current.state == SessionState::Running {
                    break current.pid.unwrap();
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();

        let result = app
            .shutdown_before(Instant::now() + Duration::from_secs(4))
            .await;
        // The supervisor cleans up through its owned Child. The fixture also
        // ends on its own if cleanup regresses.
        let alive = Path::new(&format!("/proc/{pid}")).exists();
        assert!(!alive, "the direct child survived or was never collected");
        result.unwrap();
        assert_eq!(app.engine().unreaped_scopes(), 0);
        let stopped = app.engine().session(&session.id).unwrap();
        assert_eq!(stopped.state, SessionState::Terminated);
    }

    #[tokio::test]
    async fn scope_cleanup_failure_preserves_collected_exit_code_and_fails_shutdown() {
        use devdeck_terminal::ScopeManager;
        use std::os::unix::fs::PermissionsExt;

        let root = tempfile::tempdir().unwrap();
        let run = root.path().join("run");
        std::fs::write(&run, "#!/bin/sh\nshift 6\nexec \"$@\"\n").unwrap();
        std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o700)).unwrap();
        let ctl = root.path().join("ctl");
        std::fs::write(
            &ctl,
            "#!/bin/sh\ncase \"$2\" in show) printf 'ActiveState=active\\nInvocationID=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\\n';; esac\ncase \"$*\" in *stop*) exit 1;; esac\nexit 0\n",
        )
        .unwrap();
        std::fs::set_permissions(&ctl, std::fs::Permissions::from_mode(0o700)).unwrap();
        let (engine, changes) = Engine::with_scope_manager(vec![], ScopeManager { run, ctl });
        let store = Store::open(&root.path().join("devdeck.sqlite"))
            .await
            .unwrap();
        let app = App::assemble(
            store,
            Arc::new(engine),
            changes,
            File::open(root.path()).unwrap(),
        );
        let mut launch = Launch::shell(root.path().into(), "/bin/sh".into());
        launch.args = vec!["-c".into(), "exit 12".into()];
        let session = app.launch("scope failure", launch).await.unwrap();
        tokio::time::timeout(Duration::from_secs(2), app.engine().wait_for_supervisors())
            .await
            .unwrap();
        let exited = app.engine().session(&session.id).unwrap();
        assert_eq!(exited.state, SessionState::Exited);
        assert_eq!(exited.exit_code, Some(12));
        assert_eq!(app.engine().unreaped_scopes(), 1);
        assert!(app.shutdown().await.is_err());
        app.close().await.unwrap();
    }

    #[tokio::test]
    async fn scope_cleanup_error_survives_actor_drain_without_a_final_batch() {
        use devdeck_terminal::ScopeManager;
        use std::os::unix::fs::PermissionsExt;

        let root = tempfile::tempdir().unwrap();
        let run = root.path().join("run");
        std::fs::write(&run, "#!/bin/sh\nshift 6\nexec \"$@\"\n").unwrap();
        let ctl = root.path().join("ctl");
        std::fs::write(
            &ctl,
            r#"#!/bin/sh
case "$2" in
    show) printf 'ActiveState=active\nInvocationID=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n';;
    stop)
        if [ -e "$0.first-stop" ]; then
            : > "$0.retrying"
            for i in $(seq 1 300); do
                [ ! -e "$0.release" ] || break
                sleep 0.01
            done
        fi
        : > "$0.first-stop"
        echo 'injected scope cleanup failure' >&2
        exit 1;;
esac
exit 0
"#,
        )
        .unwrap();
        for script in [&run, &ctl] {
            std::fs::set_permissions(script, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let (engine, changes) = Engine::with_scope_manager(vec![], ScopeManager { run, ctl });
        let store = Store::open(&root.path().join("devdeck.sqlite"))
            .await
            .unwrap();
        let app = App::assemble(
            store,
            Arc::new(engine),
            changes,
            File::open(root.path()).unwrap(),
        );
        let mut launch = Launch::shell(root.path().into(), "/bin/sh".into());
        launch.args = vec!["-c".into(), "exit 12".into()];
        let session = app.launch("scope failure", launch).await.unwrap();

        // Hold the cleanup retry until the actor has committed the exit.
        let committed = tokio::time::timeout(Duration::from_secs(2), async {
            while !root.path().join("ctl.retrying").is_file()
                || !app
                    .history_page(None)
                    .await
                    .unwrap()
                    .iter()
                    .any(|saved| saved.id == session.id && saved.state == SessionState::Exited)
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        std::fs::write(root.path().join("ctl.release"), "").unwrap();
        tokio::time::timeout(Duration::from_secs(2), app.engine().wait_for_supervisors())
            .await
            .unwrap();
        app.close().await.unwrap();
        committed.unwrap();

        let reopened = App::open(root.path()).await.unwrap();
        let saved = reopened.engine().session(&session.id).unwrap();
        assert_eq!(
            (saved.state, saved.exit_code),
            (SessionState::Exited, Some(12))
        );
        assert_eq!(
            saved.error.as_deref(),
            Some("Stop terminal scope: injected scope cleanup failure")
        );
    }

    #[tokio::test]
    async fn child_collection_failure_with_successful_scope_cleanup_fails_shutdown() {
        use devdeck_terminal::{ScopeManager, test_support};
        use std::{io, os::unix::fs::PermissionsExt};

        let root = tempfile::tempdir().unwrap();
        let run = root.path().join("run");
        std::fs::write(&run, "#!/bin/sh\nshift 6\nexec \"$@\"\n").unwrap();
        std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o700)).unwrap();
        let ctl = root.path().join("ctl");
        std::fs::write(
            &ctl,
            "#!/bin/sh\ncase \"$2\" in show) printf 'ActiveState=active\\nInvocationID=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\\n';; esac\ncase \"$*\" in *SIGHUP*) exit 1;; *stop*) : > \"$0.stopped\";; esac\n",
        )
        .unwrap();
        std::fs::set_permissions(&ctl, std::fs::Permissions::from_mode(0o700)).unwrap();
        let (mut engine, changes) = Engine::with_scope_manager(vec![], ScopeManager { run, ctl });
        test_support::check_child_collection(&mut engine, |child| {
            // Reap the fixture through its owned handle, then inject the status error.
            child.wait()?;
            Err(io::Error::other("injected child collection failure"))
        });
        let store = Store::open(&root.path().join("devdeck.sqlite"))
            .await
            .unwrap();
        let app = App::assemble(
            store,
            Arc::new(engine),
            changes,
            File::open(root.path()).unwrap(),
        );
        let mut launch = Launch::shell(root.path().into(), "/bin/sleep".into());
        launch.args = vec!["8".into()];
        let session = app.launch("collection failure", launch).await.unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            while app.engine().session(&session.id).unwrap().state != SessionState::Running {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();

        let shutdown = app.shutdown().await;
        assert!(root.path().join("ctl.stopped").is_file());
        assert!(!app.engine().has_active_supervisors());
        let failed = app.engine().session(&session.id).unwrap();
        assert_eq!(failed.state, SessionState::Lost);
        assert!(failed.error.unwrap().contains("child did not exit"));
        assert!(
            shutdown
                .unwrap_err()
                .to_string()
                .contains("process scopes could not be stopped")
        );
        assert_eq!(app.engine().unreaped_scopes(), 1);
        app.close().await.unwrap();
    }
}

#[cfg(test)]
mod run_profiles_tests;

/// Test-only gate that holds the startup task after the database is open.
#[cfg(test)]
mod tests_startup_gate {
    use std::{
        path::{Path, PathBuf},
        sync::Mutex,
    };

    /// The one database whose startup is held; other data directories are unaffected.
    pub(super) static HELD: Mutex<Option<PathBuf>> = Mutex::new(None);

    pub(super) fn is_held(db: &Path) -> bool {
        HELD.lock().unwrap().as_deref() == Some(db)
    }
}

#[cfg(test)]
mod lease_regressions {
    use super::*;
    use devdeck_terminal::{ScopeManager, SessionState, test_support};
    use std::os::unix::fs::PermissionsExt;

    /// Waits until the probe can take the lease, or fails after ten seconds.
    fn wait_until_free(probe: &File) {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while probe.try_lock().is_err() {
            assert!(
                std::time::Instant::now() < deadline,
                "the lease was never released"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// BL-018: dropping the runtime while a supervisor is gated before its work must keep
    /// the data directory lease until that supervisor finishes.
    #[test]
    fn lease_outlives_runtime_drop_while_supervisor_is_gated_before_spawn() {
        let root = tempfile::tempdir().unwrap();
        let lock_path = root.path().join("instance.lock");
        let ownership = File::create(&lock_path).unwrap();
        ownership.try_lock().unwrap();
        let run = root.path().join("run");
        std::fs::write(&run, "#!/bin/sh\nshift 6\nexec \"$@\"\n").unwrap();
        std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o700)).unwrap();
        let (mut engine, changes) = Engine::with_scope_manager(
            vec![],
            ScopeManager {
                run,
                ctl: super::test_scope_control(root.path()),
            },
        );
        test_support::hold_supervisors_before_work(&mut engine);
        engine.retain_lease(ownership.try_clone().unwrap());
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let store = runtime
            .block_on(Store::open(&root.path().join("devdeck.sqlite")))
            .unwrap();
        let guard = runtime.enter();
        let app = App::assemble(store, Arc::new(engine), changes, ownership);
        drop(guard);
        let mut launch = Launch::shell(root.path().into(), "/bin/sh".into());
        launch.args = vec!["-c".into(), "exit 0".into()];
        runtime.block_on(app.launch("gated", launch)).unwrap();

        // The runtime cancels the actor, which owned the first lease handle.
        drop(runtime);
        drop(app);
        let probe = File::open(&lock_path).unwrap();
        assert!(
            probe.try_lock().is_err(),
            "the lease was released while the gated supervisor could still spawn its child"
        );
        test_support::release_supervisors();
        wait_until_free(&probe);
    }

    /// BL-019: cancelling App::open while its startup task still owns the database must
    /// keep the lease until that task finishes.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cancelled_open_keeps_lease_until_startup_task_finishes() {
        let root = tempfile::tempdir().unwrap();
        let db = root.path().join("devdeck.sqlite");
        let store = Store::open(&db).await.unwrap();
        let interrupted = Session::new(
            "interrupted",
            Launch::shell(root.path().into(), "/bin/sh".into()),
        );
        store.save(&interrupted).await.unwrap();
        drop(store);

        *tests_startup_gate::HELD.lock().unwrap() = Some(db.clone());
        let cancelled =
            tokio::time::timeout(Duration::from_millis(200), App::open(root.path())).await;
        assert!(
            cancelled.is_err(),
            "open should still be waiting on startup"
        );
        let probe = File::open(root.path().join("instance.lock")).unwrap();
        assert!(
            probe.try_lock().is_err(),
            "a second opener could take the lease while startup still holds the database"
        );

        *tests_startup_gate::HELD.lock().unwrap() = None;
        wait_until_free(&probe);
        probe.unlock().unwrap();
        drop(probe);
        let reopened = App::open(root.path()).await.unwrap();
        let saved = reopened.engine().session(&interrupted.id).unwrap();
        assert_eq!(saved.state, SessionState::Lost);
        reopened.close().await.unwrap();
    }
}
