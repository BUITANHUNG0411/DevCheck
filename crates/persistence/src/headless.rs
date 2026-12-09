use crate::Store;
use anyhow::{Context, Result, ensure};

#[derive(Debug, sqlx::FromRow)]
pub struct HeadlessAttempt {
    pub id: i64,
    pub provider: String,
    pub base: String,
    pub state: String,
    pub task_id: Option<i64>,
}

impl Store {
    pub async fn recover_headless(&self) -> Result<Vec<(i64, i64)>> {
        let mut tx = self.0.begin().await?;
        sqlx::query("UPDATE headless_attempts SET state = 'interrupted' WHERE state IN ('queued', 'running')")
            .execute(&mut *tx)
            .await
            .context("Recover headless attempts")?;
        sqlx::query("UPDATE headless_patches SET state = 'interrupted', reason = 'Interrupted while applying. Inspect the working tree before retrying.' WHERE state = 'applying'")
            .execute(&mut *tx)
            .await
            .context("Recover headless patches")?;
        sqlx::query("UPDATE headless_tasks SET state = 'interrupted' WHERE state = 'running'")
            .execute(&mut *tx)
            .await
            .context("Recover headless tasks")?;
        let queued = sqlx::query_as(
            "SELECT project_id, id FROM headless_tasks WHERE state = 'queued' ORDER BY queue_sequence",
        )
        .fetch_all(&mut *tx)
        .await
        .context("Recover headless queue order")?;
        tx.commit().await.context("Recover headless work")?;
        Ok(queued)
    }

    pub async fn start_headless(&self, project: i64, provider: &str, base: &str) -> Result<i64> {
        self.claim_headless(project, None, provider, base).await
    }

    pub async fn queue_headless_attempt(
        &self,
        project: i64,
        provider: &str,
        base: &str,
    ) -> Result<i64> {
        let mut tx = self.0.begin().await?;
        let id = sqlx::query_scalar(
            "INSERT INTO headless_attempts (project_id, provider, base, state)
             VALUES (?1, ?2, ?3, 'queued') RETURNING id",
        )
        .bind(project)
        .bind(provider)
        .bind(base)
        .fetch_one(&mut *tx)
        .await
        .context("Record queued headless attempt")?;
        tx.commit()
            .await
            .context("Commit queued headless attempt")?;
        Ok(id)
    }

    pub async fn claim_headless_attempt(&self, id: i64) -> Result<()> {
        self.update_queued_headless_attempt(id, "running").await
    }

    pub async fn cancel_queued_headless_attempt(&self, id: i64) -> Result<()> {
        self.update_queued_headless_attempt(id, "cancelled").await
    }

    async fn update_queued_headless_attempt(&self, id: i64, state: &str) -> Result<()> {
        let result = sqlx::query(
            "UPDATE headless_attempts SET state = ?2 WHERE id = ?1 AND state = 'queued'",
        )
        .bind(id)
        .bind(state)
        .execute(&self.0)
        .await
        .context("Update queued headless attempt")?;
        ensure!(
            result.rows_affected() == 1,
            "Headless attempt is no longer queued"
        );
        Ok(())
    }

    pub async fn claim_headless(
        &self,
        project: i64,
        task: Option<i64>,
        provider: &str,
        base: &str,
    ) -> Result<i64> {
        let mut tx = self.0.begin().await?;
        if let Some(task) = task {
            let result = sqlx::query(
                "UPDATE headless_tasks SET state = 'running', queue_sequence = NULL
                 WHERE project_id = ?1 AND id = ?2 AND state = 'queued'
                 AND id IN (SELECT id FROM headless_ready_tasks)",
            )
            .bind(project)
            .bind(task)
            .execute(&mut *tx)
            .await
            .context("Claim queued task")?;
            ensure!(
                result.rows_affected() == 1,
                "Task is no longer queued and ready"
            );
        }
        let id = sqlx::query_scalar(
            "INSERT INTO headless_attempts (project_id, provider, base, state, task_id)
             VALUES (?1, ?2, ?3, 'running', ?4) RETURNING id",
        )
        .bind(project)
        .bind(provider)
        .bind(base)
        .bind(task)
        .fetch_one(&mut *tx)
        .await
        .context("Record approved headless attempt")?;
        tx.commit().await.context("Start headless attempt")?;
        Ok(id)
    }

    pub async fn finish_headless(&self, id: i64, state: &str) -> Result<()> {
        let mut tx = self.0.begin().await?;
        let task: Option<i64> = sqlx::query_scalar(
            "UPDATE headless_attempts SET state = ?2 WHERE id = ?1 AND state = 'running'
             RETURNING task_id",
        )
        .bind(id)
        .bind(state)
        .fetch_optional(&mut *tx)
        .await
        .context("Record headless outcome")?
        .context("Headless attempt is already settled")?;
        if let Some(task) = task {
            let task_state = match state {
                "succeeded" => "produced",
                "cancelled" | "interrupted" => state,
                _ => "failed",
            };
            sqlx::query("UPDATE headless_tasks SET state = ?2 WHERE id = ?1")
                .bind(task)
                .bind(task_state)
                .execute(&mut *tx)
                .await
                .context("Record task outcome")?;
        }
        tx.commit().await.context("Finish headless attempt")
    }

    pub async fn headless_attempts(&self, project: i64) -> Result<Vec<HeadlessAttempt>> {
        sqlx::query_as(
            "WITH history AS (
                SELECT id, provider, base, state, task_id FROM headless_attempts
                WHERE project_id = ?1 AND state NOT IN ('queued', 'running')
                ORDER BY id DESC LIMIT 50
             )
             SELECT id, provider, base, state, task_id FROM history
             UNION ALL
             SELECT id, provider, base, state, task_id FROM headless_attempts
             WHERE project_id = ?1 AND state IN ('queued', 'running')
             ORDER BY id DESC",
        )
        .bind(project)
        .fetch_all(&self.0)
        .await
        .context("List headless attempts")
    }
}
