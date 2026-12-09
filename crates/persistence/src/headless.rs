use crate::Store;
use anyhow::{Context, Result, ensure};

#[derive(Debug, sqlx::FromRow)]
pub struct HeadlessAttempt {
    pub id: i64,
    pub provider: String,
    pub base: String,
    pub state: String,
}

impl Store {
    pub async fn recover_headless(&self) -> Result<()> {
        sqlx::query("UPDATE headless_attempts SET state = 'interrupted' WHERE state = 'running'")
            .execute(&self.0)
            .await
            .context("Recover headless attempts")?;
        Ok(())
    }

    pub async fn start_headless(&self, project: i64, provider: &str, base: &str) -> Result<i64> {
        sqlx::query_scalar(
            "INSERT INTO headless_attempts (project_id, provider, base, state)
             VALUES (?1, ?2, ?3, 'running') RETURNING id",
        )
        .bind(project)
        .bind(provider)
        .bind(base)
        .fetch_one(&self.0)
        .await
        .context("Record approved headless attempt")
    }

    pub async fn finish_headless(&self, id: i64, state: &str) -> Result<()> {
        let result = sqlx::query(
            "UPDATE headless_attempts SET state = ?2 WHERE id = ?1 AND state = 'running'",
        )
        .bind(id)
        .bind(state)
        .execute(&self.0)
        .await
        .context("Record headless outcome")?;
        ensure!(
            result.rows_affected() == 1,
            "Headless attempt is already settled"
        );
        Ok(())
    }

    pub async fn headless_attempts(&self, project: i64) -> Result<Vec<HeadlessAttempt>> {
        sqlx::query_as(
            "SELECT id, provider, base, state FROM headless_attempts
             WHERE project_id = ?1 ORDER BY id DESC LIMIT 50",
        )
        .bind(project)
        .fetch_all(&self.0)
        .await
        .context("List headless attempts")
    }
}
