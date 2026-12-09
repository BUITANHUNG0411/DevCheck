//! Approval, admission and durable outcomes for shipped headless attempts.
mod sandbox;
mod snapshot;
mod stream;

use crate::{
    App,
    ai_cli::{AiProvider, Installation, SearchPath},
    projects::revalidate,
};
use anyhow::{Context, Result, ensure};
use devdeck_persistence::HeadlessAttempt;
use devdeck_terminal::directory::{descriptor_path, open_canonical_directory};
use serde::Serialize;
use std::{
    fs::File,
    sync::{Arc, Mutex},
    time::Duration,
};
use tempfile::TempDir;
use tokio::{
    sync::{oneshot, watch},
    time::{Instant, timeout, timeout_at},
};

const PREPARE_TIMEOUT: Duration = Duration::from_secs(20);
const APPROVAL_LIFETIME: Duration = Duration::from_secs(300);
const MAX_PROMPT: usize = 65536;

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Approval {
    token: String,
    project: String,
    path: String,
    provider: AiProvider,
    base: String,
    upstreams: &'static [&'static str],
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
}

impl From<HeadlessAttempt> for Attempt {
    fn from(value: HeadlessAttempt) -> Self {
        Self {
            id: value.id.to_string(),
            provider: value.provider,
            base: value.base,
            state: value.state,
        }
    }
}

struct Prepared {
    approval: Approval,
    project: i64,
    expires: Instant,
    root: TempDir,
    provider: sandbox::Provider,
}

struct Running {
    token: String,
    id: Option<i64>,
    cancel: Option<watch::Sender<bool>>,
    result: watch::Receiver<Option<Result<i64, &'static str>>>,
}

#[derive(Default)]
struct State {
    closed: bool,
    preparing: bool,
    pending: Option<Prepared>,
    running: Option<Running>,
}

#[derive(Default)]
pub(crate) struct Runner {
    state: Arc<Mutex<State>>,
    lease: Option<File>,
}

impl Runner {
    pub(crate) fn owned(lease: File) -> Self {
        Self {
            lease: Some(lease),
            state: Arc::default(),
        }
    }

    fn reserve(&self) -> Result<Preparation<'_>> {
        let mut state = self.state.lock().expect("Headless state lock");
        ensure!(
            !state.closed && !state.preparing && state.running.is_none(),
            "Headless runner is busy or shutting down"
        );
        state.preparing = true;
        state.pending = None;
        Ok(Preparation(self))
    }

    fn request_shutdown(&self) -> Option<watch::Receiver<Option<Result<i64, &'static str>>>> {
        let mut state = self.state.lock().expect("Headless state lock");
        state.closed = true;
        state.pending = None;
        state.running.as_ref().map(|run| {
            if let Some(cancel) = &run.cancel {
                cancel.send_replace(true);
            }
            run.result.clone()
        })
    }

    pub(crate) async fn shutdown(&self, deadline: Instant) -> Result<()> {
        if let Some(mut result) = self.request_shutdown() {
            wait_for_result(&mut result, deadline).await?;
        }
        Ok(())
    }
}

impl Drop for Runner {
    fn drop(&mut self) {
        self.request_shutdown();
    }
}

struct Preparation<'a>(&'a Runner);

impl Drop for Preparation<'_> {
    fn drop(&mut self) {
        self.0.state.lock().expect("Headless state lock").preparing = false;
    }
}

async fn wait_for_result(
    result: &mut watch::Receiver<Option<Result<i64, &'static str>>>,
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
        self.prepare_headless_with(id, kind, installed_provider)
            .await
    }

    async fn prepare_headless_with(
        &self,
        id: &str,
        kind: AiProvider,
        provider: impl FnOnce(AiProvider, &std::path::Path) -> Result<sandbox::Provider>
        + Send
        + 'static,
    ) -> Result<Approval> {
        let _reservation = self.headless.reserve()?;
        let project = self.registered_project(id).await?;
        let key = project.id;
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
        let base = timeout(PREPARE_TIMEOUT, async {
            let directory = descriptor_path(&directory);
            let base = snapshot::base(&directory).await?;
            snapshot::materialize(&directory, &base, &root.path().join("source")).await?;
            Ok::<_, anyhow::Error>(base)
        })
        .await
        .context("Prepare Git snapshot timed out")??;

        let approval = Approval {
            token: uuid::Uuid::new_v4().to_string(),
            project: id.to_owned(),
            path,
            provider: kind,
            base,
            upstreams: provider.upstreams,
        };
        let expires = Instant::now() + APPROVAL_LIFETIME;
        {
            let mut state = self.headless.state.lock().expect("Headless state lock");
            ensure!(!state.closed, "Headless runner is shutting down");
            state.pending = Some(Prepared {
                root,
                project: key,
                approval: approval.clone(),
                provider,
                expires,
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

    /// Starts an App-owned supervisor. Losing the IPC caller cannot abandon a run.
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
        let pending;
        let cancelled;
        let settled;
        {
            let mut state = self.headless.state.lock().expect("Headless state lock");
            ensure!(
                !state.closed && state.running.is_none(),
                "Headless runner is busy or shutting down"
            );
            let candidate = state
                .pending
                .as_ref()
                .context("Prepare a headless snapshot first")?;
            ensure!(
                candidate.approval.token == token && candidate.expires > Instant::now(),
                "Headless snapshot approval is invalid or expired"
            );
            pending = state.pending.take().context("Missing prepared snapshot")?;
            let (cancel, receiver) = watch::channel(false);
            let (sender, result) = watch::channel(None);
            cancelled = receiver;
            settled = sender;
            state.running = Some(Running {
                token: token.into(),
                id: None,
                cancel: Some(cancel),
                result,
            });
        }
        let (started, id) = oneshot::channel();
        let state = Arc::clone(&self.headless.state);
        let store = self.store.clone();
        tokio::spawn(async move {
            let _lease = lease;
            let kind = pending.approval.provider;
            let attempt = store
                .start_headless(pending.project, provider_name(kind), &pending.approval.base)
                .await;
            let outcome = match attempt {
                Ok(id) => {
                    if let Some(run) = &mut state.lock().expect("Headless state lock").running {
                        run.id = Some(id);
                    }
                    let _ = started.send(Ok(id.to_string()));
                    let secret = credential(&pending);
                    let result = execute(pending, &prompt, &secret, cancelled.clone()).await;
                    // Linearize cancellation after teardown, before publishing the
                    // outcome. A late request reports that the run already settled.
                    let cancelled = {
                        let mut state = state.lock().expect("Headless state lock");
                        if let Some(run) = &mut state.running {
                            run.cancel.take();
                        }
                        *cancelled.borrow()
                    };
                    match result {
                        Ok(outcome) => {
                            let outcome = if cancelled {
                                Outcome::Cancelled
                            } else {
                                outcome
                            };
                            store.finish_headless(id, outcome.db()).await.map(|()| id)
                        }
                        Err(error) => Err(error),
                    }
                }
                Err(error) => {
                    let _ = started.send(Err("Could not record approved headless attempt"));
                    Err(error)
                }
            };
            let outcome = outcome.map_err(|error| {
                tracing::warn!(%error, "Headless supervisor could not settle");
                "Headless attempt could not settle. Check whether it is interrupted after restart."
            });
            let mut state = state.lock().expect("Headless state lock");
            settled.send_replace(Some(outcome));
            state.running = None;
        });
        id.await
            .context("Headless supervisor exited unexpectedly")?
            .map_err(anyhow::Error::msg)
    }

    pub async fn cancel_headless(&self, token: &str) -> Result<()> {
        let mut result = {
            let mut state = self.headless.state.lock().expect("Headless state lock");
            if state
                .pending
                .as_ref()
                .is_some_and(|pending| pending.approval.token == token)
            {
                state.pending = None;
                return Ok(());
            }
            let run = state
                .running
                .as_ref()
                .filter(|run| {
                    run.token == token || run.id.is_some_and(|id| id.to_string() == token)
                })
                .context("Headless attempt is no longer active")?;
            run.cancel
                .as_ref()
                .context("Headless attempt is already settling")?
                .send_replace(true);
            run.result.clone()
        };
        wait_for_result(&mut result, Instant::now() + crate::SHUTDOWN_TIMEOUT).await?;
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

async fn execute(
    pending: Prepared,
    prompt: &str,
    secret: &str,
    cancel: watch::Receiver<bool>,
) -> Result<Outcome> {
    let outcome = sandbox::run(
        pending.root.path(),
        pending.approval.provider,
        &pending.provider,
        secret,
        prompt,
        cancel,
    )
    .await;
    tokio::task::spawn_blocking(move || drop(pending.root)).await?;
    outcome
}

#[cfg(test)]
mod tests;
