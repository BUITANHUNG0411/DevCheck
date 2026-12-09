use crate::Store;
use anyhow::{Context, Result, ensure};

#[derive(Debug, sqlx::FromRow)]
pub struct HeadlessPatch {
    pub attempt_id: i64,
    pub task_id: Option<i64>,
    pub base: String,
    pub digest: String,
    pub patch: String,
    pub state: String,
    pub reason: String,
}

impl Store {
    /// Records the reviewed patch of a succeeded attempt. A rejected derivation
    /// is stored with an empty body and the reason it cannot be applied.
    pub async fn record_headless_patch(
        &self,
        attempt: i64,
        base: &str,
        digest: &str,
        patch: &str,
        rejected: Option<&str>,
    ) -> Result<()> {
        let result = sqlx::query(
            "INSERT INTO headless_patches (attempt_id, base, digest, patch, state, reason)
             SELECT id, ?2, ?3, ?4, ?5, ?6 FROM headless_attempts
             WHERE id = ?1 AND state = 'succeeded' AND base = ?2",
        )
        .bind(attempt)
        .bind(base)
        .bind(digest)
        .bind(if rejected.is_some() { "" } else { patch })
        .bind(if rejected.is_some() {
            "rejected"
        } else {
            "ready"
        })
        .bind(rejected.unwrap_or(""))
        .execute(&self.0)
        .await
        .context("Record headless patch")?;
        ensure!(result.rows_affected() == 1, "Attempt cannot carry a patch");
        Ok(())
    }

    pub async fn headless_patch(
        &self,
        project: i64,
        attempt: i64,
    ) -> Result<Option<HeadlessPatch>> {
        sqlx::query_as(
            "SELECT patch.attempt_id, attempt.task_id, patch.base, patch.digest, patch.patch,
                    patch.state, patch.reason
             FROM headless_patches patch
             JOIN headless_attempts attempt ON attempt.id = patch.attempt_id
             WHERE attempt.project_id = ?1 AND attempt.id = ?2",
        )
        .bind(project)
        .bind(attempt)
        .fetch_optional(&self.0)
        .await
        .context("Read headless patch")
    }

    /// Moves a ready patch to `applying` only when the approved digest matches.
    pub async fn begin_headless_patch_apply(&self, attempt: i64, digest: &str) -> Result<()> {
        let result = sqlx::query(
            "UPDATE headless_patches SET state = 'applying'
             WHERE attempt_id = ?1 AND digest = ?2 AND state = 'ready'",
        )
        .bind(attempt)
        .bind(digest)
        .execute(&self.0)
        .await
        .context("Start headless patch apply")?;
        ensure!(
            result.rows_affected() == 1,
            "The patch is no longer ready to apply"
        );
        Ok(())
    }

    /// Returns a patch to `ready` after the working tree was verified unchanged.
    pub async fn abort_headless_patch_apply(&self, attempt: i64, reason: &str) -> Result<()> {
        sqlx::query(
            "UPDATE headless_patches SET state = 'ready', reason = ?2
             WHERE attempt_id = ?1 AND state = 'applying'",
        )
        .bind(attempt)
        .bind(reason)
        .execute(&self.0)
        .await
        .context("Return headless patch to ready")?;
        Ok(())
    }

    /// Records that a failed apply could not be verified as rolled back.
    pub async fn interrupt_headless_patch_apply(&self, attempt: i64, reason: &str) -> Result<()> {
        let result = sqlx::query(
            "UPDATE headless_patches SET state = 'interrupted', reason = ?2
             WHERE attempt_id = ?1 AND state = 'applying'",
        )
        .bind(attempt)
        .bind(reason)
        .execute(&self.0)
        .await
        .context("Mark headless patch interrupted")?;
        ensure!(
            result.rows_affected() == 1,
            "The patch is not being applied"
        );
        Ok(())
    }

    /// Records a successful apply and integrates the task in one transaction.
    pub async fn complete_headless_patch_apply(&self, attempt: i64) -> Result<()> {
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let result = sqlx::query(
            "UPDATE headless_patches SET state = 'applied', reason = ''
             WHERE attempt_id = ?1 AND state = 'applying'",
        )
        .bind(attempt)
        .execute(&mut *tx)
        .await
        .context("Record applied headless patch")?;
        ensure!(
            result.rows_affected() == 1,
            "The patch is not being applied"
        );
        let task: Option<i64> =
            sqlx::query_scalar("SELECT task_id FROM headless_attempts WHERE id = ?1")
                .bind(attempt)
                .fetch_one(&mut *tx)
                .await
                .context("Read headless patch task")?;
        if let Some(task) = task {
            // Only the newest successful attempt of a task can integrate it.
            let result = sqlx::query(
                "UPDATE headless_tasks SET state = 'applied'
                 WHERE state IN ('produced', 'applied') AND id = ?1 AND (
                     SELECT MAX(newest.id) FROM headless_attempts newest
                     WHERE newest.task_id = ?1
                 ) = ?2",
            )
            .bind(task)
            .bind(attempt)
            .execute(&mut *tx)
            .await
            .context("Record applied task result")?;
            ensure!(
                result.rows_affected() == 1,
                "Attempt has no result to apply"
            );
        }
        tx.commit().await.context("Commit headless patch apply")
    }
}
