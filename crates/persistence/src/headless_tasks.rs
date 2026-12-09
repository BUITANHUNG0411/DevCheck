use crate::Store;
use anyhow::{Context, Result, ensure};

#[derive(Debug, sqlx::FromRow)]
pub struct HeadlessTask {
    pub id: i64,
    pub name: String,
    pub state: String,
    pub ready: bool,
    pub dependencies: String,
}

impl Store {
    pub async fn save_headless_task(
        &self,
        project: i64,
        task: Option<i64>,
        name: &str,
        dependencies: &[i64],
    ) -> Result<i64> {
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let id: i64 = if let Some(task) = task {
            sqlx::query_scalar(
                "UPDATE headless_tasks SET name = ?3, revision = revision + 1
                 WHERE project_id = ?1 AND id = ?2 AND state = 'pending' RETURNING id",
            )
            .bind(project)
            .bind(task)
            .bind(name)
            .fetch_optional(&mut *tx)
            .await?
            .context("Only pending tasks in this project can be edited")?
        } else {
            sqlx::query_scalar(
                "INSERT INTO headless_tasks (project_id, name) VALUES (?1, ?2) RETURNING id",
            )
            .bind(project)
            .bind(name)
            .fetch_one(&mut *tx)
            .await?
        };
        sqlx::query("DELETE FROM headless_dependencies WHERE task_id = ?1")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        for dependency in dependencies {
            ensure!(id != *dependency, "A task cannot depend on itself");
            let exists: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM headless_tasks WHERE project_id = ?1 AND id = ?2)",
            )
            .bind(project)
            .bind(dependency)
            .fetch_one(&mut *tx)
            .await?;
            ensure!(exists, "Unknown dependency {dependency} in this project");
            let cycle: bool = sqlx::query_scalar(
                "WITH RECURSIVE prerequisites(id) AS (
                     SELECT ?1
                     UNION
                     SELECT link.prerequisite_id FROM headless_dependencies link
                     JOIN prerequisites parent ON link.task_id = parent.id
                 ) SELECT EXISTS(SELECT 1 FROM prerequisites WHERE id = ?2)",
            )
            .bind(dependency)
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
            ensure!(!cycle, "Task dependencies cannot form a cycle");
            sqlx::query("INSERT INTO headless_dependencies VALUES (?1, ?2)")
                .bind(id)
                .bind(dependency)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await.context("Save headless task")?;
        Ok(id)
    }

    pub async fn headless_tasks(&self, project: i64) -> Result<Vec<HeadlessTask>> {
        sqlx::query_as(
            "SELECT task.id, task.name, task.state, ready.id IS NOT NULL AS ready,
                COALESCE((SELECT group_concat(prerequisite_id ORDER BY prerequisite_id)
                          FROM headless_dependencies WHERE task_id = task.id), '') AS dependencies
             FROM headless_tasks task
             LEFT JOIN headless_ready_tasks ready ON ready.id = task.id
             WHERE task.project_id = ?1
             ORDER BY task.queue_sequence NULLS LAST, task.id",
        )
        .bind(project)
        .fetch_all(&self.0)
        .await
        .context("List headless tasks")
    }

    pub async fn headless_task_revision(&self, project: i64, task: i64) -> Result<Option<i64>> {
        sqlx::query_scalar(
            "SELECT task.revision FROM headless_ready_tasks ready
              JOIN headless_tasks task ON task.id = ready.id
              WHERE task.project_id = ?1 AND task.id = ?2",
        )
        .bind(project)
        .bind(task)
        .fetch_optional(&self.0)
        .await
        .context("Check task prerequisites")
    }

    pub async fn queue_headless_task(&self, task: i64, revision: i64) -> Result<()> {
        let result = sqlx::query(
            "UPDATE headless_tasks SET state = 'queued',
                queue_sequence = COALESCE(queue_sequence,
                    (SELECT COALESCE(MAX(queue_sequence), 0) + 1 FROM headless_tasks))
             WHERE id = ?1 AND revision = ?2 AND id IN (SELECT id FROM headless_ready_tasks)",
        )
        .bind(task)
        .bind(revision)
        .execute(&self.0)
        .await
        .context("Queue approved task")?;
        ensure!(
            result.rows_affected() == 1,
            "Task changed or is no longer ready"
        );
        Ok(())
    }

    pub async fn cancel_queued_headless_task(&self, project: i64, task: i64) -> Result<()> {
        let result = sqlx::query(
            "UPDATE headless_tasks SET state = 'cancelled', revision = revision + 1, queue_sequence = NULL
             WHERE project_id = ?1 AND id = ?2 AND state IN ('pending', 'queued')",
        )
        .bind(project)
        .bind(task)
        .execute(&self.0)
        .await
        .context("Cancel queued task")?;
        ensure!(result.rows_affected() == 1, "Task is no longer active");
        Ok(())
    }

    /// Called after the corresponding successful attempt has been applied.
    pub async fn mark_headless_applied(&self, attempt: i64) -> Result<()> {
        let result = sqlx::query(
            "UPDATE headless_tasks SET state = 'applied'
             WHERE state IN ('produced', 'applied') AND id = (
                 SELECT task_id FROM headless_attempts
                 WHERE id = ?1 AND state = 'succeeded' AND id = (
                     SELECT MAX(newest.id) FROM headless_attempts newest
                     WHERE newest.task_id = headless_attempts.task_id
                 )
             )",
        )
        .bind(attempt)
        .execute(&self.0)
        .await
        .context("Record applied task result")?;
        ensure!(
            result.rows_affected() == 1,
            "Attempt has no result to apply"
        );
        Ok(())
    }
}
