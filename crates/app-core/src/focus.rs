use crate::App;
use anyhow::{Context, Result, ensure};
use devdeck_persistence::{FocusSegment, Store};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::{
    sync::{mpsc, oneshot},
    task::JoinHandle,
    time::{MissedTickBehavior, interval_at},
};

const CHECKPOINT_INTERVAL: Duration = Duration::from_secs(5);
const MINUTE_MS: i64 = 60_000;

#[derive(Clone, Copy)]
struct Reading {
    monotonic: Instant,
    utc_ms: i64,
}

impl Reading {
    fn now() -> Self {
        let utc_ms = match SystemTime::now().duration_since(UNIX_EPOCH) {
            Ok(elapsed) => elapsed.as_millis() as i64,
            Err(error) => -(error.duration().as_millis() as i64),
        };
        Self {
            monotonic: Instant::now(),
            utc_ms,
        }
    }
}

struct Active {
    id: i64,
    project_path: Option<String>,
    target_ms: i64,
    elapsed_before_run: i64,
    run: Option<Reading>,
    segment: i64,
}

impl Active {
    fn segment_at(&self, now: Reading) -> Option<FocusSegment> {
        self.run
            .map(|run| FocusSegment {
                number: self.segment,
                started_utc_ms: run.utc_ms,
                elapsed_ms: now
                    .monotonic
                    .saturating_duration_since(run.monotonic)
                    .as_millis() as i64,
            })
            .map(|mut segment| {
                segment.elapsed_ms = segment
                    .elapsed_ms
                    .min(self.target_ms - self.elapsed_before_run);
                segment
            })
    }

    fn report(&self, now: Reading) -> FocusTimer {
        let elapsed = self.segment_at(now).map_or(0, |segment| segment.elapsed_ms);
        FocusTimer {
            id: self.id.to_string(),
            project_path: self.project_path.clone(),
            remaining_ms: self.target_ms - self.elapsed_before_run - elapsed,
            paused: self.run.is_none(),
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FocusTimer {
    id: String,
    project_path: Option<String>,
    remaining_ms: i64,
    paused: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FocusStatus {
    timer: Option<FocusTimer>,
    checkpoint_error: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FocusRecord {
    id: String,
    project_path: Option<String>,
    started_utc_ms: i64,
    status: String,
    elapsed_ms: i64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FocusTotal {
    period: String,
    today: bool,
    project_path: Option<String>,
    elapsed_ms: i64,
    sessions: i64,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FocusAction {
    Pause,
    Resume,
    Finish,
    Discard,
}

enum Request {
    Status,
    Start {
        minutes: u16,
        project: Option<devdeck_persistence::ProjectRecord>,
    },
    Change {
        id: i64,
        action: FocusAction,
    },
}

#[derive(Default)]
struct State {
    active: Option<Active>,
    checkpoint_error: bool,
}

impl State {
    async fn request(
        &mut self,
        store: &Store,
        request: Request,
        now: Reading,
    ) -> Result<FocusStatus> {
        match request {
            Request::Status => {}
            Request::Start { minutes, project } => {
                ensure!(self.active.is_none(), "A focus session is already active");
                ensure!((1..=180).contains(&minutes), "Choose 1 to 180 minutes");
                let id = store
                    .start_focus(project.as_ref().map(|project| project.id), now.utc_ms)
                    .await?;
                self.active = Some(Active {
                    id,
                    project_path: project.map(|project| project.path),
                    target_ms: i64::from(minutes) * MINUTE_MS,
                    elapsed_before_run: 0,
                    run: Some(now),
                    segment: 0,
                });
                self.checkpoint_error = false;
            }
            Request::Change { id, action } => self.change(store, id, action, now).await?,
        }
        Ok(FocusStatus {
            timer: self.active.as_ref().map(|timer| timer.report(now)),
            checkpoint_error: self.checkpoint_error,
        })
    }

    async fn change(
        &mut self,
        store: &Store,
        id: i64,
        action: FocusAction,
        now: Reading,
    ) -> Result<()> {
        let Some(active) = self.active.as_mut().filter(|active| active.id == id) else {
            if matches!(action, FocusAction::Finish) {
                return store.save_focus(id, None, true).await;
            }
            // A retried Pause after the session completed at expiry is a no-op.
            if matches!(action, FocusAction::Pause) && store.focus_completed(id).await? {
                return Ok(());
            }
            anyhow::bail!("Focus session is no longer active");
        };
        let segment = active.segment_at(now);
        // Expiry completes the session before any action, so a Discard cannot
        // delete time that already reached the target.
        if let Some(segment) = segment
            .filter(|segment| segment.elapsed_ms + active.elapsed_before_run == active.target_ms)
        {
            store.save_focus(id, Some(segment), true).await?;
            self.active = None;
            self.checkpoint_error = false;
            return Ok(());
        }
        match action {
            FocusAction::Pause => {
                if let Some(segment) = segment {
                    store.save_focus(id, Some(segment), false).await?;
                    active.elapsed_before_run += segment.elapsed_ms;
                    active.run = None;
                    self.checkpoint_error = false;
                }
            }
            FocusAction::Resume => {
                if active.run.is_none() {
                    active.segment += 1;
                    active.run = Some(now);
                }
            }
            FocusAction::Finish => {
                store.save_focus(id, segment, true).await?;
                self.active = None;
                self.checkpoint_error = false;
            }
            FocusAction::Discard => {
                store.discard_focus(id).await?;
                self.active = None;
                self.checkpoint_error = false;
            }
        }
        Ok(())
    }

    async fn checkpoint(&mut self, store: &Store, now: Reading) -> Result<()> {
        let Some(active) = &self.active else {
            return Ok(());
        };
        let Some(segment) = active.segment_at(now) else {
            return Ok(());
        };
        let finished = segment.elapsed_ms + active.elapsed_before_run == active.target_ms;
        let result = store.save_focus(active.id, Some(segment), finished).await;
        self.checkpoint_error = result.is_err();
        result?;
        if finished {
            self.active = None;
        }
        Ok(())
    }
}

type Message = (Request, oneshot::Sender<Result<FocusStatus>>);

pub(super) struct Handle {
    requests: mpsc::Sender<Message>,
    task: JoinHandle<()>,
}

impl Handle {
    pub(super) fn spawn(store: Store, lease: File) -> Self {
        let (requests, mut incoming) = mpsc::channel::<Message>(8);
        let task = tokio::spawn(async move {
            // Hold data-directory ownership until the last admitted write settles.
            let _lease = lease;
            let mut state = State::default();
            let mut ticks = interval_at(
                tokio::time::Instant::now() + CHECKPOINT_INTERVAL,
                CHECKPOINT_INTERVAL,
            );
            ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    message = incoming.recv() => {
                        let Some((request, reply)) = message else { break };
                        let _ = reply.send(state.request(&store, request, Reading::now()).await);
                    }
                    _ = ticks.tick() => {
                        if let Err(error) = state.checkpoint(&store, Reading::now()).await {
                            tracing::warn!(%error, "Checkpoint focus session");
                        }
                    }
                }
            }
        });
        Self { requests, task }
    }

    async fn request(&self, request: Request) -> Result<FocusStatus> {
        let (reply, result) = oneshot::channel();
        self.requests
            .try_send((request, reply))
            .map_err(|error| match error {
                mpsc::error::TrySendError::Full(_) => anyhow::anyhow!("Focus is busy. Try again."),
                mpsc::error::TrySendError::Closed(_) => anyhow::anyhow!("Focus is unavailable"),
            })?;
        result.await.context("Focus worker stopped")?
    }

    pub(super) async fn close(self) -> Result<()> {
        drop(self.requests);
        self.task.await.context("Focus worker stopped")
    }
}

fn parse_id(id: &str) -> Result<i64> {
    ensure!(
        !id.is_empty()
            && id.len() <= 19
            && !id.starts_with('0')
            && id.bytes().all(|byte| byte.is_ascii_digit()),
        "Invalid focus session ID"
    );
    id.parse().context("Invalid focus session ID")
}

impl App {
    fn focus_worker(&self) -> Result<&Handle> {
        self.focus.as_ref().context("Focus is unavailable")
    }

    pub async fn focus_status(&self) -> Result<FocusStatus> {
        self.focus_worker()?.request(Request::Status).await
    }

    pub async fn start_focus(&self, minutes: u16, project: Option<&str>) -> Result<FocusStatus> {
        let project = match project {
            Some(id) => Some(self.registered_project(id).await?),
            None => None,
        };
        self.focus_worker()?
            .request(Request::Start { minutes, project })
            .await
    }

    pub async fn change_focus(&self, id: &str, action: FocusAction) -> Result<FocusStatus> {
        self.focus_worker()?
            .request(Request::Change {
                id: parse_id(id)?,
                action,
            })
            .await
    }

    pub async fn focus_history(&self, before: Option<&str>) -> Result<Vec<FocusRecord>> {
        Ok(self
            .store
            .focus_history(before.map(parse_id).transpose()?)
            .await?
            .into_iter()
            .map(|row| FocusRecord {
                id: row.id.to_string(),
                project_path: row.project_path,
                started_utc_ms: row.started_utc_ms,
                status: row.status,
                elapsed_ms: row.elapsed_ms,
            })
            .collect())
    }

    pub async fn focus_statistics(&self) -> Result<Vec<FocusTotal>> {
        Ok(self
            .store
            .focus_statistics(Reading::now().utc_ms)
            .await?
            .into_iter()
            .map(|row| FocusTotal {
                period: row.period,
                today: row.today,
                project_path: row.project_path,
                elapsed_ms: row.elapsed_ms,
                sessions: row.sessions,
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clock() -> impl Fn(u64, i64) -> Reading {
        let origin = Instant::now();
        move |ms, utc_ms| Reading {
            monotonic: origin + Duration::from_millis(ms),
            utc_ms,
        }
    }

    #[tokio::test]
    async fn monotonic_time_survives_wall_clock_jumps_and_repeated_pause_resume() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(&root.path().join("focus.sqlite"))
            .await
            .unwrap();
        let mut state = State::default();
        let now = clock();
        let utc_start = 1_710_050_000_000;
        state
            .request(
                &store,
                Request::Start {
                    minutes: 25,
                    project: None,
                },
                now(0, utc_start),
            )
            .await
            .unwrap();
        let id = state.active.as_ref().unwrap().id;

        state
            .change(
                &store,
                id,
                FocusAction::Pause,
                now(1_250, utc_start - 3_600_000),
            )
            .await
            .unwrap();
        state
            .change(&store, id, FocusAction::Pause, now(10_000, utc_start))
            .await
            .unwrap();
        let paused = state
            .active
            .as_ref()
            .unwrap()
            .report(now(20_000, utc_start));
        assert!(paused.paused);
        assert_eq!(paused.remaining_ms, 1_498_750);

        state
            .change(
                &store,
                id,
                FocusAction::Resume,
                now(20_000, utc_start + 3_600_000),
            )
            .await
            .unwrap();
        state
            .change(&store, id, FocusAction::Resume, now(21_000, utc_start))
            .await
            .unwrap();
        let running = state
            .active
            .as_ref()
            .unwrap()
            .report(now(22_500, utc_start));
        assert!(!running.paused);
        assert_eq!(running.remaining_ms, 1_496_250);

        state
            .change(&store, id, FocusAction::Finish, now(22_500, utc_start))
            .await
            .unwrap();
        let history = store.focus_history(None).await.unwrap();
        assert_eq!(history[0].elapsed_ms, 3_750);
        assert_eq!(history[0].started_utc_ms, utc_start);
    }

    #[tokio::test]
    async fn restart_recovers_only_the_latest_durable_checkpoint() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(&root.path().join("devdeck.sqlite"))
            .await
            .unwrap();
        let mut state = State::default();
        let now = clock();
        let utc_start = 1_710_050_000_000;
        state
            .request(
                &store,
                Request::Start {
                    minutes: 25,
                    project: None,
                },
                now(0, utc_start),
            )
            .await
            .unwrap();
        state
            .checkpoint(&store, now(5_000, utc_start + 5_000))
            .await
            .unwrap();
        state
            .checkpoint(&store, now(10_000, utc_start + 10_000))
            .await
            .unwrap();
        assert_eq!(
            state
                .active
                .as_ref()
                .unwrap()
                .report(now(14_900, utc_start + 14_900))
                .remaining_ms,
            1_485_100
        );
        drop(state);
        drop(store);

        let reopened = App::open(root.path()).await.unwrap();
        assert!(reopened.focus_status().await.unwrap().timer.is_none());
        let history = reopened.focus_history(None).await.unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].status, "interrupted");
        assert_eq!(history[0].elapsed_ms, 10_000);
        assert_eq!(history[0].started_utc_ms, utc_start);
        assert!(reopened.focus_statistics().await.unwrap().is_empty());
        assert!(
            reopened
                .change_focus(&history[0].id, FocusAction::Finish)
                .await
                .is_err()
        );
        assert!(
            reopened
                .start_focus(25, None)
                .await
                .unwrap()
                .timer
                .is_some()
        );
        reopened.close().await.unwrap();
    }

    #[tokio::test]
    async fn running_timer_checkpoints_without_ui_requests() {
        let root = tempfile::tempdir().unwrap();
        let app = App::open(root.path()).await.unwrap();
        let id = app.start_focus(25, None).await.unwrap().timer.unwrap().id;
        tokio::time::sleep(CHECKPOINT_INTERVAL + Duration::from_secs(1)).await;
        app.close().await.unwrap();

        let reopened = App::open(root.path()).await.unwrap();
        let history = reopened.focus_history(None).await.unwrap();
        assert_eq!(history[0].id, id);
        assert_eq!(history[0].status, "interrupted");
        assert!(history[0].elapsed_ms > 0);
        reopened.close().await.unwrap();
    }

    #[tokio::test]
    async fn concurrent_finish_and_a_late_retry_record_the_session_once() {
        let root = tempfile::tempdir().unwrap();
        let app = App::open(root.path()).await.unwrap();
        let project = app
            .register_project(root.path().canonicalize().unwrap().to_str().unwrap())
            .await
            .unwrap();
        assert!(app.start_focus(0, None).await.is_err());
        assert!(app.start_focus(181, None).await.is_err());
        assert!(app.start_focus(25, Some("999")).await.is_err());
        let started = app.start_focus(25, Some(&project.id)).await.unwrap();
        let id = started.timer.unwrap().id;
        assert!(app.start_focus(25, None).await.is_err());

        let (first, second) = tokio::join!(
            app.change_focus(&id, FocusAction::Finish),
            app.change_focus(&id, FocusAction::Finish)
        );
        assert!(first.unwrap().timer.is_none());
        assert!(second.unwrap().timer.is_none());

        let next_id = app.start_focus(25, None).await.unwrap().timer.unwrap().id;
        assert_ne!(id, next_id);
        let retry = app.change_focus(&id, FocusAction::Finish).await.unwrap();
        assert_eq!(retry.timer.unwrap().id, next_id);
        app.change_focus(&next_id, FocusAction::Discard)
            .await
            .unwrap();
        let history = app.focus_history(None).await.unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].id, id);
        assert_eq!(
            history[0].project_path.as_deref(),
            Some(project.path.as_str())
        );
        assert_eq!(history[0].status, "completed");
        let totals = app.focus_statistics().await.unwrap();
        assert_eq!(
            totals
                .iter()
                .find(|row| row.period == "week")
                .unwrap()
                .sessions,
            1
        );
        app.close().await.unwrap();
    }

    #[tokio::test]
    async fn repeated_pause_after_expiry_returns_the_completed_session() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(&root.path().join("focus.sqlite"))
            .await
            .unwrap();
        let mut state = State::default();
        let now = clock();
        state
            .request(
                &store,
                Request::Start {
                    minutes: 1,
                    project: None,
                },
                now(0, 1_710_050_000_000),
            )
            .await
            .unwrap();
        let id = state.active.as_ref().unwrap().id;
        state
            .checkpoint(&store, now(95_000, 1_710_050_095_000))
            .await
            .unwrap();
        assert!(state.active.is_none());

        state
            .change(
                &store,
                id,
                FocusAction::Pause,
                now(96_000, 1_710_050_096_000),
            )
            .await
            .unwrap();
        let history = store.focus_history(None).await.unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].status, "completed");
        assert_eq!(history[0].elapsed_ms, 60_000);
    }

    #[tokio::test]
    async fn discard_after_expiry_before_checkpoint_keeps_the_completed_session() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(&root.path().join("focus.sqlite"))
            .await
            .unwrap();
        let mut state = State::default();
        let now = clock();
        state
            .request(
                &store,
                Request::Start {
                    minutes: 1,
                    project: None,
                },
                now(0, 1_710_050_000_000),
            )
            .await
            .unwrap();
        let id = state.active.as_ref().unwrap().id;
        state
            .change(
                &store,
                id,
                FocusAction::Discard,
                now(60_500, 1_710_050_060_500),
            )
            .await
            .unwrap();
        assert!(state.active.is_none());
        let history = store.focus_history(None).await.unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].status, "completed");
        assert_eq!(history[0].elapsed_ms, 60_000);
    }

    #[tokio::test]
    async fn expiry_completes_at_the_target_even_after_a_delayed_checkpoint() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(&root.path().join("focus.sqlite"))
            .await
            .unwrap();
        let mut state = State::default();
        let now = clock();
        state
            .request(
                &store,
                Request::Start {
                    minutes: 1,
                    project: None,
                },
                now(0, 1_710_050_000_000),
            )
            .await
            .unwrap();
        state
            .checkpoint(&store, now(95_000, 1_710_050_095_000))
            .await
            .unwrap();
        assert!(state.active.is_none());
        let history = store.focus_history(None).await.unwrap();
        assert_eq!(history[0].elapsed_ms, 60_000);
        assert_eq!(history[0].status, "completed");
    }
}
