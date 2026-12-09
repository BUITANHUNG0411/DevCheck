//! Approval, admission and durable outcomes for shipped headless attempts.
mod patch;
mod sandbox;
mod snapshot;
mod stream;
mod tasks;
pub use patch::PatchView;
pub use tasks::Task;

use crate::{
    App,
    ai_cli::{AiProvider, Installation, SearchPath},
    projects::revalidate,
};
use anyhow::{Context, Result, ensure};
use devdeck_persistence::{HeadlessAttempt, Store};
use devdeck_terminal::directory::{descriptor_path, open_canonical_directory};
use serde::Serialize;
use std::{
    collections::{HashMap, VecDeque},
    fs::File,
    sync::{Arc, Mutex},
    time::Duration,
};
use tempfile::TempDir;
use tokio::{
    sync::watch,
    time::{Instant, timeout, timeout_at},
};

const PREPARE_TIMEOUT: Duration = Duration::from_secs(20);
const APPROVAL_LIFETIME: Duration = Duration::from_secs(300);
const MAX_PROMPT: usize = 65536;
const WORKERS: usize = 2;
const QUEUE_LIMIT: usize = 16;
const SETTLE_ATTEMPTS: usize = 5;
const SETTLE_RETRY_DELAY: Duration = Duration::from_millis(50);
const CLAIM_RETRY_DELAYS: [Duration; 5] = [
    Duration::from_millis(100),
    Duration::from_millis(200),
    Duration::from_millis(400),
    Duration::from_millis(800),
    Duration::from_millis(1600),
];

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Approval {
    token: String,
    project: String,
    path: String,
    provider: AiProvider,
    base: String,
    upstreams: &'static [&'static str],
    #[serde(skip_serializing_if = "Option::is_none")]
    task: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    Succeeded,
    Failed,
    Cancelled,
    Denied,
    InvalidStream,
    Unavailable,
    TimedOut,
}

impl Outcome {
    fn db(self) -> &'static str {
        match self {
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Denied => "denied",
            Self::InvalidStream => "invalidStream",
            Self::Unavailable => "unavailable",
            Self::TimedOut => "timedOut",
        }
    }
}

#[derive(Serialize)]
pub struct Attempt {
    id: String,
    provider: String,
    base: String,
    state: String,
    #[serde(rename = "taskId", skip_serializing_if = "Option::is_none")]
    task_id: Option<String>,
}

impl From<HeadlessAttempt> for Attempt {
    fn from(value: HeadlessAttempt) -> Self {
        Self {
            id: value.id.to_string(),
            provider: value.provider,
            base: value.base,
            state: value.state,
            task_id: value.task_id.map(|id| id.to_string()),
        }
    }
}

struct Prepared {
    approval: Approval,
    project: i64,
    task: Option<(i64, i64)>,
    expires: Instant,
    root: TempDir,
    provider: sandbox::Provider,
    objects: snapshot::ObjectStore,
}

type Completion = Option<Result<i64, &'static str>>;

struct Running {
    project: i64,
    task: Option<i64>,
    id: Option<i64>,
    cancel: Option<watch::Sender<bool>>,
    user_cancelled: bool,
    result: watch::Receiver<Completion>,
}

struct Work {
    attempt: Option<i64>,
    pending: Prepared,
    prompt: String,
    credential: Box<dyn FnOnce(&Prepared) -> String + Send>,
    lease: Option<File>,
    claim_retry: Option<(usize, Instant)>,
}

enum QueueEntry {
    AwaitingApproval { project: i64, task: i64 },
    Approved(Box<Work>),
}

impl QueueEntry {
    fn task(&self) -> Option<(i64, i64)> {
        match self {
            Self::AwaitingApproval { project, task } => Some((*project, *task)),
            Self::Approved(work) => work
                .pending
                .task
                .map(|(task, _)| (work.pending.project, task)),
        }
    }
}

#[derive(Default)]
struct State {
    closed: bool,
    preparing: bool,
    prepare_cancel: Option<watch::Sender<bool>>,
    pending: Option<Prepared>,
    queued: VecDeque<QueueEntry>,
    running: HashMap<String, Running>,
    /// Test-only: outcome writes to reject before the next one succeeds.
    #[cfg(test)]
    settle_faults: usize,
}

#[derive(Default)]
pub(crate) struct Runner {
    state: Arc<Mutex<State>>,
    actions: Arc<tokio::sync::Mutex<()>>,
    lease: Option<File>,
    #[cfg(test)]
    stall_prepare: std::sync::atomic::AtomicBool,
    #[cfg(test)]
    last_prepare_root: Mutex<Option<std::path::PathBuf>>,
}

impl Runner {
    pub(crate) fn owned(lease: File, queued: Vec<(i64, i64)>) -> Self {
        let state = State {
            queued: queued
                .into_iter()
                .map(|(project, task)| QueueEntry::AwaitingApproval { project, task })
                .collect(),
            ..State::default()
        };
        Self {
            lease: Some(lease),
            state: Arc::new(Mutex::new(state)),
            actions: Arc::default(),
            #[cfg(test)]
            stall_prepare: std::sync::atomic::AtomicBool::new(false),
            #[cfg(test)]
            last_prepare_root: Mutex::new(None),
        }
    }

    fn reserve(&self) -> Result<Preparation<'_>> {
        let mut state = self.state.lock().expect("Headless state lock");
        ensure!(
            !state.closed && !state.preparing,
            "Headless runner is busy or shutting down"
        );
        state.preparing = true;
        state.pending = None;
        let (cancel, cancelled) = watch::channel(false);
        state.prepare_cancel = Some(cancel);
        Ok(Preparation {
            runner: self,
            cancelled,
        })
    }

    fn request_shutdown(&self) -> Vec<watch::Receiver<Completion>> {
        close_queue(&mut self.state.lock().expect("Headless state lock"))
    }

    pub(crate) async fn shutdown(&self, deadline: Instant) -> Result<()> {
        let results = self.request_shutdown();
        // Finish durable admissions before surrendering the directory lease.
        drop(
            timeout_at(deadline, self.actions.lock())
                .await
                .context("Wait for headless queue changes")?,
        );
        let mut failure = Ok(());
        for mut result in results {
            if let Err(error) = wait_for_result(&mut result, deadline).await {
                failure = Err(error);
            }
        }
        failure
    }
}

impl Drop for Runner {
    fn drop(&mut self) {
        self.request_shutdown();
    }
}

fn close_queue(state: &mut State) -> Vec<watch::Receiver<Completion>> {
    state.closed = true;
    if let Some(cancel) = state.prepare_cancel.take() {
        cancel.send_replace(true);
    }
    let discarded = (state.pending.take(), std::mem::take(&mut state.queued));
    if let Ok(runtime) = tokio::runtime::Handle::try_current() {
        runtime.spawn_blocking(move || drop(discarded));
    }
    state
        .running
        .values()
        .map(|run| {
            if let Some(cancel) = &run.cancel {
                cancel.send_replace(true);
            }
            run.result.clone()
        })
        .collect()
}

struct Preparation<'a> {
    runner: &'a Runner,
    cancelled: watch::Receiver<bool>,
}

impl Drop for Preparation<'_> {
    fn drop(&mut self) {
        let mut state = self.runner.state.lock().expect("Headless state lock");
        state.preparing = false;
        state.prepare_cancel = None;
    }
}

async fn wait_for_result(
    result: &mut watch::Receiver<Completion>,
    deadline: Instant,
) -> Result<i64> {
    (*timeout_at(deadline, result.wait_for(Option::is_some))
        .await
        .context("Headless shutdown deadline expired")?
        .context("Headless supervisor exited unexpectedly")?)
    .context("Missing headless outcome")?
    .map_err(anyhow::Error::msg)
}

fn provider_name(provider: AiProvider) -> &'static str {
    match provider {
        AiProvider::Codex => "codex",
        AiProvider::Antigravity => "antigravity",
    }
}

fn installed_provider(kind: AiProvider, root: &std::path::Path) -> Result<sandbox::Provider> {
    ensure!(
        matches!(kind, AiProvider::Codex),
        "AGY headless is unavailable because no private prompt input is configured"
    );
    let Installation::Available { executable } = SearchPath::from_environment().find(kind) else {
        anyhow::bail!("Headless provider is unavailable");
    };
    let name = "codex";
    let args = [
        "--ask-for-approval",
        "never",
        "exec",
        "--json",
        "--skip-git-repo-check",
        "--sandbox",
        "danger-full-access",
        "-",
    ];
    // Copy a user-installed standalone executable into the read-only runtime.
    // System installations can use their adjacent read-only files under /usr.
    let program = if executable.starts_with("/usr") {
        executable
            .into_os_string()
            .into_string()
            .map_err(|_| anyhow::anyhow!("Invalid provider path"))?
    } else {
        ensure!(
            executable.metadata()?.len() <= 256 * 1024 * 1024,
            "Provider executable is too large"
        );
        std::fs::copy(executable, root.join("provider").join(name))?;
        format!("/provider/{name}")
    };
    Ok(sandbox::Provider {
        program,
        args: args.iter().map(ToString::to_string).collect(),
        upstreams: &["api.openai.com:443"],
    })
}

impl App {
    pub async fn prepare_headless(&self, id: &str, kind: AiProvider) -> Result<Approval> {
        self.prepare_snapshot(id, kind, None, installed_provider)
            .await
    }

    #[cfg(test)]
    async fn prepare_headless_with(
        &self,
        id: &str,
        kind: AiProvider,
        provider: impl FnOnce(AiProvider, &std::path::Path) -> Result<sandbox::Provider>
        + Send
        + 'static,
    ) -> Result<Approval> {
        self.prepare_snapshot(id, kind, None, provider).await
    }

    async fn prepare_snapshot(
        &self,
        id: &str,
        kind: AiProvider,
        task: Option<i64>,
        provider: impl FnOnce(AiProvider, &std::path::Path) -> Result<sandbox::Provider>
        + Send
        + 'static,
    ) -> Result<Approval> {
        let mut reservation = self.headless.reserve()?;
        let project = self.registered_project(id).await?;
        let key = project.id;
        let scheduled = if let Some(task) = task {
            let revision = self
                .store
                .headless_task_revision(key, task)
                .await?
                .context("Task needs applied prerequisites and must be available for approval")?;
            ensure!(
                !is_active_task(
                    &self.headless.state.lock().expect("Headless state lock"),
                    task
                ),
                "Task already has a live approval"
            );
            Some((task, revision))
        } else {
            None
        };
        let path = project.path.clone();
        let (directory, root, provider) = tokio::task::spawn_blocking(move || {
            let directory = open_canonical_directory(&revalidate(&project.path)?)?;
            let root = tempfile::Builder::new()
                .prefix("devdeck-headless-")
                .tempdir()?;
            sandbox::prepare_root(root.path())?;
            let provider = provider(kind, root.path())?;
            Ok::<_, anyhow::Error>((directory, root, provider))
        })
        .await
        .context("Prepare headless runner")??;
        #[cfg(test)]
        {
            *self
                .headless
                .last_prepare_root
                .lock()
                .expect("prepare root") = Some(root.path().to_path_buf());
        }
        #[cfg(test)]
        let stall = self
            .headless
            .stall_prepare
            .load(std::sync::atomic::Ordering::SeqCst);
        let snapshot = timeout(PREPARE_TIMEOUT, async {
            #[cfg(test)]
            if stall {
                tokio::time::sleep(Duration::from_secs(60)).await;
            }
            let directory = descriptor_path(&directory);
            let base = snapshot::base(&directory).await?;
            snapshot::materialize(&directory, &base, &root.path().join("source")).await?;
            let objects = snapshot::object_store(&directory).await?;
            Ok::<_, anyhow::Error>((base, objects))
        });
        let outcome: anyhow::Result<_> = tokio::select! {
            result = snapshot => result.context("Prepare Git snapshot timed out").and_then(|inner| inner),
            _ = reservation.cancelled.wait_for(|cancelled| *cancelled) => Err(anyhow::anyhow!("Headless runner is shutting down")),
        };
        let (base, objects) = match outcome {
            Ok(value) => value,
            Err(error) => {
                // Remove the temporary copy before reporting failure, off the executor threads.
                let _ = tokio::task::spawn_blocking(move || drop(root)).await;
                return Err(error);
            }
        };

        let approval = Approval {
            token: uuid::Uuid::new_v4().to_string(),
            project: id.to_owned(),
            path,
            provider: kind,
            base,
            upstreams: provider.upstreams,
            task: task.map(|id| id.to_string()),
        };
        let expires = Instant::now() + APPROVAL_LIFETIME;
        {
            let mut state = self.headless.state.lock().expect("Headless state lock");
            ensure!(!state.closed, "Headless runner is shutting down");
            state.pending = Some(Prepared {
                root,
                project: key,
                task: scheduled,
                approval: approval.clone(),
                provider,
                expires,
                objects,
            });
        }
        let state = Arc::downgrade(&self.headless.state);
        let token = approval.token.clone();
        tokio::spawn(async move {
            tokio::time::sleep_until(expires).await;
            if let Some(state) = state.upgrade() {
                let expired = {
                    let mut state = state.lock().expect("Headless state lock");
                    if state
                        .pending
                        .as_ref()
                        .is_some_and(|pending| pending.approval.token == token)
                    {
                        state.pending.take()
                    } else {
                        None
                    }
                };
                if let Some(expired) = expired {
                    tokio::task::spawn_blocking(move || drop(expired));
                }
            }
        });
        Ok(approval)
    }

    /// Admits work to the App-owned queue and returns a cancellation handle.
    /// Losing the IPC caller cannot abandon approved work.
    pub async fn approve_headless(&self, token: &str, prompt: String) -> Result<String> {
        self.approve_headless_with(token, prompt, |pending| {
            if !pending.provider.upstreams.is_empty()
                && matches!(pending.approval.provider, AiProvider::Codex)
            {
                std::env::var("OPENAI_API_KEY").unwrap_or_default()
            } else {
                String::new()
            }
        })
        .await
    }

    async fn approve_headless_with(
        &self,
        token: &str,
        prompt: String,
        credential: impl FnOnce(&Prepared) -> String + Send + 'static,
    ) -> Result<String> {
        ensure!(
            !prompt.trim().is_empty() && prompt.len() <= MAX_PROMPT && !prompt.contains('\0'),
            "Enter a prompt of at most 64 KiB"
        );
        ensure!(token.len() == 36, "Invalid headless approval");
        let lease = self
            .headless
            .lease
            .as_ref()
            .map(File::try_clone)
            .transpose()?;
        let state = Arc::clone(&self.headless.state);
        let actions = Arc::clone(&self.headless.actions);
        let store = self.store.clone();
        let token = token.to_owned();
        // Keep the durable approval and admission together even if IPC disconnects.
        tokio::spawn(async move {
            let _actions = actions.lock().await;
            let (pending, recovered) = {
                let mut state = state.lock().expect("Headless state lock");
                ensure!(!state.closed, "Headless runner is shutting down");
                let candidate = state
                    .pending
                    .as_ref()
                    .context("Prepare a headless snapshot first")?;
                ensure!(
                    candidate.approval.token == token && candidate.expires > Instant::now(),
                    "Headless snapshot approval is invalid or expired"
                );
                let recovered = if let Some((task, _)) = candidate.task {
                    ensure!(
                        !is_active_task(&state, task),
                        "Task already has a live approval"
                    );
                    let key = (candidate.project, task);
                    state
                        .queued
                        .iter()
                        .any(|entry| entry.task() == Some(key))
                        .then_some(key)
                } else {
                    None
                };
                ensure!(
                    recovered.is_some() || state.queued.len() < QUEUE_LIMIT,
                    "Headless queue is full"
                );
                (
                    state.pending.take().context("Missing prepared snapshot")?,
                    recovered,
                )
            };
            let admission = if let Some((task, revision)) = pending.task {
                store
                    .queue_headless_task(task, revision)
                    .await
                    .map(|()| None)
            } else {
                store
                    .queue_headless_attempt(
                        pending.project,
                        provider_name(pending.approval.provider),
                        &pending.approval.base,
                    )
                    .await
                    .map(Some)
            };
            let attempt = match admission {
                Ok(attempt) => attempt,
                Err(error) => {
                    let mut locked = state.lock().expect("Headless state lock");
                    if !locked.closed
                        && !locked.preparing
                        && locked.pending.is_none()
                        && pending.expires > Instant::now()
                    {
                        locked.pending = Some(pending);
                    } else {
                        tokio::task::spawn_blocking(move || drop(pending));
                    }
                    return Err(error);
                }
            };
            let handle = attempt
                .or(pending.task.map(|(task, _)| task))
                .expect("Admitted headless work has an ID")
                .to_string();
            let mut locked = state.lock().expect("Headless state lock");
            if locked.closed {
                tokio::task::spawn_blocking(move || drop(pending));
                return Ok(handle);
            }
            let entry = QueueEntry::Approved(Box::new(Work {
                attempt,
                pending,
                prompt,
                credential: Box::new(credential),
                lease,
                claim_retry: None,
            }));
            if let Some(key) = recovered {
                // Claims, admissions and cancellations share the actions lock.
                let slot = locked
                    .queued
                    .iter_mut()
                    .find(|entry| entry.task() == Some(key))
                    .expect("Recovered queue entry");
                *slot = entry;
            } else {
                locked.queued.push_back(entry);
            }
            dispatch(&state, &actions, &store);
            Ok(handle)
        })
        .await
        .context("Headless admission exited unexpectedly")?
    }

    pub async fn cancel_headless(&self, token: &str) -> Result<()> {
        let token = token.to_owned();
        let lease = self
            .headless
            .lease
            .as_ref()
            .map(File::try_clone)
            .transpose()?;
        let state = Arc::clone(&self.headless.state);
        let actions = Arc::clone(&self.headless.actions);
        let store = self.store.clone();
        let result = tokio::spawn(async move {
            let _lease = lease;
            let _actions = actions.lock().await;
            let (index, id) = {
                let mut locked = state.lock().expect("Headless state lock");
                if locked
                    .pending
                    .as_ref()
                    .is_some_and(|pending| pending.approval.token == token)
                {
                    let pending = locked.pending.take();
                    tokio::task::spawn_blocking(move || drop(pending));
                    return Ok(None);
                }
                let queued = locked.queued.iter().enumerate().find_map(|(index, entry)| {
                    let QueueEntry::Approved(work) = entry else {
                        return None;
                    };
                    let id = work.attempt?;
                    (work.pending.approval.token == token || id.to_string() == token)
                        .then_some((index, id))
                });
                if let Some(queued) = queued {
                    queued
                } else if let Some(run) = locked.running.iter_mut().find_map(|(approval, run)| {
                    (run.task.is_none()
                        && (approval == &token
                            || run.id.is_some_and(|id| id.to_string() == token)))
                    .then_some(run)
                }) {
                    return request_cancel(run).map(Some);
                } else {
                    // An admitted snapshot (queued without an attempt yet, or a scheduled run)
                    // must be cancelled through its own path, and a numeric handle names an
                    // attempt or task rather than a snapshot. Only an unmatched snapshot token
                    // expired or already settled, so only it has nothing left to discard.
                    let admitted = locked.queued.iter().any(|entry| {
                        matches!(entry, QueueEntry::Approved(work) if work.pending.approval.token == token)
                    }) || locked.running.keys().any(|approval| approval == &token);
                    ensure!(
                        !admitted
                            && uuid::Uuid::parse_str(&token)
                                .is_ok_and(|id| id.hyphenated().to_string() == token),
                        "Headless attempt is no longer active"
                    );
                    return Ok(None);
                }
            };
            store.cancel_queued_headless_attempt(id).await?;
            let work = state
                .lock()
                .expect("Headless state lock")
                .queued
                .remove(index);
            tokio::task::spawn_blocking(move || drop(work));
            dispatch(&state, &actions, &store);
            Ok(None)
        })
        .await
        .context("Headless cancellation exited unexpectedly")??;
        if let Some(mut result) = result {
            wait_for_result(&mut result, Instant::now() + crate::SHUTDOWN_TIMEOUT).await?;
        }
        Ok(())
    }

    pub async fn headless_attempts(&self, project: &str) -> Result<Vec<Attempt>> {
        let project = self.registered_project(project).await?;
        Ok(self
            .store
            .headless_attempts(project.id)
            .await?
            .into_iter()
            .map(Attempt::from)
            .collect())
    }
}

fn is_active_task(state: &State, task: i64) -> bool {
    state.running.values().any(|run| run.task == Some(task))
        || state
            .queued
            .iter()
            .any(|entry| matches!(entry, QueueEntry::Approved(work) if work.pending.task.is_some_and(|(id, _)| id == task)))
}

fn request_cancel(run: &mut Running) -> Result<watch::Receiver<Completion>> {
    run.cancel
        .as_ref()
        .context("Headless attempt is already settling")?
        .send_replace(true);
    run.user_cancelled = true;
    Ok(run.result.clone())
}

/// Claims share the actions lock with admission and cancellation. The reserved
/// slot stays occupied through teardown and durable settlement.
fn dispatch(state: &Arc<Mutex<State>>, actions: &Arc<tokio::sync::Mutex<()>>, store: &Store) {
    let state = Arc::clone(state);
    let actions = Arc::clone(actions);
    let store = store.clone();
    tokio::spawn(async move {
        let claim = actions.lock().await;
        let (mut work, token, cancelled, settled) = {
            let mut locked = state.lock().expect("Headless state lock");
            let Some(QueueEntry::Approved(head)) = locked.queued.front() else {
                return;
            };
            if locked.closed
                || locked.running.len() >= WORKERS
                || head
                    .claim_retry
                    .is_some_and(|(_, due)| Instant::now() < due)
            {
                return;
            }
            let Some(QueueEntry::Approved(work)) = locked.queued.pop_front() else {
                unreachable!("Approved queue head");
            };
            let token = work.pending.approval.token.clone();
            let (cancel, cancelled) = watch::channel(false);
            let (settled, result) = watch::channel(None);
            locked.running.insert(
                token.clone(),
                Running {
                    project: work.pending.project,
                    task: work.pending.task.map(|(id, _)| id),
                    id: None,
                    cancel: Some(cancel),
                    user_cancelled: false,
                    result,
                },
            );
            (work, token, cancelled, settled)
        };
        let pending = &work.pending;
        let attempt = if let Some(id) = work.attempt {
            store.claim_headless_attempt(id).await.map(|()| id)
        } else {
            store
                .claim_headless(
                    pending.project,
                    pending.task.map(|(id, _)| id),
                    provider_name(pending.approval.provider),
                    &pending.approval.base,
                )
                .await
        };
        let id = match attempt {
            Ok(id) => id,
            Err(error) => {
                tracing::warn!(%error, "Headless supervisor could not claim queued work");
                let retry_at = {
                    let mut locked = state.lock().expect("Headless state lock");
                    locked.running.remove(&token);
                    settled.send_replace(Some(Err("Headless attempt could not start")));
                    if locked.closed {
                        tokio::task::spawn_blocking(move || drop(work));
                        None
                    } else if let Some((task, _)) = work.pending.task {
                        // A failed scheduled claim requires new approval in place.
                        locked.queued.push_front(QueueEntry::AwaitingApproval {
                            project: work.pending.project,
                            task,
                        });
                        tokio::task::spawn_blocking(move || drop(work));
                        None
                    } else {
                        let retries = work.claim_retry.map_or(0, |(count, _)| count);
                        let due = CLAIM_RETRY_DELAYS
                            .get(retries)
                            .map(|delay| Instant::now() + *delay);
                        if let Some(due) = due {
                            work.claim_retry = Some((retries + 1, due));
                        }
                        locked.queued.push_front(QueueEntry::Approved(work));
                        due
                    }
                };
                drop(claim);
                if let Some(due) = retry_at {
                    // Keep the head cancellable and release both locks during backoff.
                    tokio::time::sleep_until(due).await;
                    dispatch(&state, &actions, &store);
                }
                return;
            }
        };
        {
            let mut locked = state.lock().expect("Headless state lock");
            locked
                .running
                .get_mut(&token)
                .expect("Active headless slot")
                .id = Some(id);
        }
        drop(claim);
        dispatch(&state, &actions, &store);
        let Work {
            pending,
            prompt,
            credential,
            lease: _lease,
            ..
        } = *work;
        let scheduled = pending.task.is_some();
        let secret = credential(&pending);
        let (result, record) = match execute(pending, &prompt, &secret, cancelled.clone()).await {
            Ok((outcome, record)) => (Ok(outcome), record),
            Err(error) => (Err(error), None),
        };
        // Requests after this point report that the attempt is settling.
        let user_cancelled = {
            let mut locked = state.lock().expect("Headless state lock");
            let run = locked
                .running
                .get_mut(&token)
                .expect("Active headless slot");
            run.cancel.take();
            run.user_cancelled
        };
        let outcome = match result {
            Ok(outcome) => {
                let outcome = match (*cancelled.borrow(), user_cancelled, scheduled) {
                    (true, false, true) => "interrupted",
                    (true, _, _) => Outcome::Cancelled.db(),
                    _ => outcome.db(),
                };
                let settled = settle(&store, &state, id, outcome).await.map(|()| id);
                // The patch is recorded only after the attempt is durably succeeded.
                if let Some(record) = record.filter(|_| outcome == Outcome::Succeeded.db())
                    && settled.is_ok()
                    && let Err(error) = store
                        .record_headless_patch(
                            id,
                            &record.base,
                            &record.digest,
                            &record.patch,
                            record.rejected.as_deref(),
                        )
                        .await
                {
                    tracing::warn!(%error, "Headless supervisor could not record the patch");
                }
                settled
            }
            Err(error) => {
                // Without confirmed teardown, no replacement worker may start. The
                // attempt still gets a durable, restart-recoverable terminal state
                // instead of remaining `running` with no supervisor.
                close_queue(&mut state.lock().expect("Headless state lock"));
                if let Err(settle_error) = settle(&store, &state, id, "interrupted").await {
                    tracing::warn!(error = %settle_error, "Headless interruption could not be recorded");
                }
                Err(error)
            }
        };
        let outcome = outcome.map_err(|error| {
            tracing::warn!(%error, "Headless supervisor could not settle");
            "Headless attempt could not settle. Check whether it is interrupted after restart."
        });
        let mut locked = state.lock().expect("Headless state lock");
        settled.send_replace(Some(outcome));
        locked.running.remove(&token);
        dispatch(&state, &actions, &store);
    });
}

/// Retries a transiently rejected outcome write before the worker releases its slot.
async fn settle(store: &Store, state: &Mutex<State>, id: i64, outcome: &str) -> Result<()> {
    let mut delay = SETTLE_RETRY_DELAY;
    for attempt in 1..SETTLE_ATTEMPTS {
        match settle_once(store, state, id, outcome).await {
            Ok(()) => return Ok(()),
            Err(error) => {
                tracing::warn!(%error, attempt, "Headless outcome write failed; retrying");
                tokio::time::sleep(delay).await;
                delay *= 2;
            }
        }
    }
    settle_once(store, state, id, outcome).await
}

async fn settle_once(store: &Store, state: &Mutex<State>, id: i64, outcome: &str) -> Result<()> {
    #[cfg(test)]
    {
        let mut locked = state.lock().expect("Headless state lock");
        if locked.settle_faults > 0 {
            locked.settle_faults -= 1;
            drop(locked);
            anyhow::bail!("injected SQLite rejection");
        }
    }
    #[cfg(not(test))]
    let _ = state;
    store.finish_headless(id, outcome).await
}

async fn execute(
    pending: Prepared,
    prompt: &str,
    secret: &str,
    cancel: watch::Receiver<bool>,
) -> Result<(Outcome, Option<patch::Record>)> {
    let run = sandbox::run(
        pending.root.path(),
        pending.approval.provider,
        &pending.provider,
        secret,
        prompt,
        cancel,
    )
    .await;
    let (outcome, export) = match run {
        Ok(run) => (Ok(run.outcome), run.export),
        Err(error) => (Err(error), Vec::new()),
    };
    // Derive the reviewable patch from the provider's export before the snapshot is discarded.
    let record = match &outcome {
        Ok(Outcome::Succeeded) => Some(
            patch::derive_export(
                &export,
                &pending.approval.base,
                &pending.objects,
                &pending.root.path().join("patch"),
            )
            .await,
        ),
        _ => None,
    };
    tokio::task::spawn_blocking(move || drop(pending.root)).await?;
    Ok((outcome?, record))
}

#[cfg(test)]
mod tests;
