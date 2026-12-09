use super::*;
use std::collections::BTreeSet;

const MAX_DEPENDENCIES: usize = 32;
const MAX_TASK_NAME: usize = 120;

#[derive(Serialize)]
pub struct Task {
    pub id: String,
    pub name: String,
    pub state: String,
    pub ready: bool,
    pub dependencies: Vec<String>,
}

fn task_id(raw: &str) -> Result<i64> {
    raw.parse::<i64>()
        .ok()
        .filter(|id| *id > 0 && id.to_string() == raw)
        .context("Invalid headless task ID")
}

impl App {
    pub async fn save_headless_task(
        &self,
        project: &str,
        task: Option<&str>,
        name: &str,
        dependencies: Vec<String>,
    ) -> Result<String> {
        let task = task.map(task_id).transpose()?;
        let name = name.trim();
        ensure!(
            !name.is_empty() && name.len() <= MAX_TASK_NAME && !name.chars().any(char::is_control),
            "Enter a task name of up to {MAX_TASK_NAME} bytes"
        );
        ensure!(
            dependencies.len() <= MAX_DEPENDENCIES,
            "Too many task dependencies"
        );
        let dependencies = dependencies
            .iter()
            .map(|id| task_id(id))
            .collect::<Result<BTreeSet<_>>>()?;
        let project = self.registered_project(project).await?;
        let _actions = self.headless.actions.lock().await;
        Ok(self
            .store
            .save_headless_task(
                project.id,
                task,
                name,
                &dependencies.into_iter().collect::<Vec<_>>(),
            )
            .await?
            .to_string())
    }

    pub async fn headless_tasks(&self, project: &str) -> Result<Vec<Task>> {
        let project = self.registered_project(project).await?;
        let tasks = self.store.headless_tasks(project.id).await?;
        let state = self.headless.state.lock().expect("Headless state lock");
        Ok(tasks
            .into_iter()
            .map(|task| {
                let active = is_active_task(&state, task.id);
                let status = if task.state == "queued" && !active {
                    "approvalRequired".into()
                } else {
                    task.state
                };
                Task {
                    id: task.id.to_string(),
                    name: task.name,
                    state: status,
                    ready: task.ready && !active,
                    dependencies: task
                        .dependencies
                        .split(',')
                        .filter(|id| !id.is_empty())
                        .map(str::to_owned)
                        .collect(),
                }
            })
            .collect())
    }

    pub async fn prepare_headless_task(
        &self,
        project: &str,
        task: &str,
        provider: AiProvider,
    ) -> Result<Approval> {
        self.prepare_snapshot(project, provider, Some(task_id(task)?), installed_provider)
            .await
    }

    pub async fn cancel_headless_task(&self, project: &str, task: &str) -> Result<()> {
        let task = task_id(task)?;
        let project = self.registered_project(project).await?.id;
        let deadline = Instant::now() + crate::SHUTDOWN_TIMEOUT;
        let store = self.store.clone();
        let state = Arc::clone(&self.headless.state);
        let actions = Arc::clone(&self.headless.actions);
        let lease = self
            .headless
            .lease
            .as_ref()
            .map(File::try_clone)
            .transpose()?;
        let result = tokio::spawn(async move {
            let _lease = lease;
            let _actions = actions.lock().await;
            {
                let mut locked = state.lock().expect("Headless state lock");
                if let Some(run) = locked
                    .running
                    .values_mut()
                    .find(|run| run.project == project && run.task == Some(task))
                {
                    return request_cancel(run).map(Some);
                }
            }
            // Dispatch also takes the actions lock, so the queued work remains
            // available for dispatch if the cancellation write fails.
            store.cancel_queued_headless_task(project, task).await?;
            let mut locked = state.lock().expect("Headless state lock");
            let queued = locked
                .queued
                .iter()
                .position(|entry| entry.task() == Some((project, task)))
                .and_then(|index| locked.queued.remove(index));
            let pending = if locked.pending.as_ref().is_some_and(|pending| {
                pending.project == project && pending.task.is_some_and(|(id, _)| id == task)
            }) {
                locked.pending.take()
            } else {
                None
            };
            tokio::task::spawn_blocking(move || drop((queued, pending)));
            dispatch(&state, &actions, &store);
            Ok(None)
        })
        .await
        .context("Headless cancellation exited unexpectedly")??;
        if let Some(mut result) = result {
            wait_for_result(&mut result, deadline).await?;
        }
        Ok(())
    }

    /// Record integration of the exact successful attempt after patch application.
    /// The desktop has no command for asserting that an attempt was applied.
    pub async fn mark_headless_applied(&self, attempt: &str) -> Result<()> {
        self.store.mark_headless_applied(task_id(attempt)?).await
    }
}
