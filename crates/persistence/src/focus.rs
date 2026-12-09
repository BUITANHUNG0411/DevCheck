use crate::Store;
use anyhow::{Context, Result, ensure};

#[derive(Clone, Copy)]
pub struct FocusSegment {
    pub number: i64,
    pub started_utc_ms: i64,
    pub elapsed_ms: i64,
}

#[derive(Debug, sqlx::FromRow)]
pub struct FocusRecord {
    pub id: i64,
    pub project_path: Option<String>,
    pub started_utc_ms: i64,
    pub status: String,
    pub elapsed_ms: i64,
}

#[derive(Debug, sqlx::FromRow)]
pub struct FocusTotal {
    pub period: String,
    pub today: bool,
    pub project_path: Option<String>,
    pub elapsed_ms: i64,
    pub sessions: i64,
}

impl Store {
    pub async fn recover_focus(&self) -> Result<()> {
        sqlx::query("UPDATE focus_sessions SET status = 'interrupted' WHERE status = 'active'")
            .execute(&self.0)
            .await
            .context("Recover interrupted focus session")?;
        Ok(())
    }

    pub async fn start_focus(&self, project: Option<i64>, started_utc_ms: i64) -> Result<i64> {
        sqlx::query_scalar(
            "INSERT INTO focus_sessions (project_id, started_utc_ms) VALUES (?1, ?2) RETURNING id",
        )
        .bind(project)
        .bind(started_utc_ms)
        .fetch_one(&self.0)
        .await
        .context("Start focus session")
    }

    /// The segment and completion commit together. A retry of a committed finish
    /// leaves both the record and its time unchanged.
    pub async fn save_focus(
        &self,
        id: i64,
        segment: Option<FocusSegment>,
        finish: bool,
    ) -> Result<()> {
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let status: Option<String> =
            sqlx::query_scalar("SELECT status FROM focus_sessions WHERE id = ?1")
                .bind(id)
                .fetch_optional(&mut *tx)
                .await?;
        if finish && status.as_deref() == Some("completed") {
            return Ok(());
        }
        ensure!(
            status.as_deref() == Some("active"),
            "Focus session is no longer active"
        );
        if let Some(segment) = segment.filter(|segment| segment.elapsed_ms > 0) {
            sqlx::query(
                "INSERT INTO focus_segments VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(session_id, segment) DO UPDATE SET elapsed_ms = excluded.elapsed_ms",
            )
            .bind(id)
            .bind(segment.number)
            .bind(segment.started_utc_ms)
            .bind(segment.elapsed_ms)
            .execute(&mut *tx)
            .await
            .context("Checkpoint focus time")?;
        }
        if finish {
            sqlx::query("UPDATE focus_sessions SET status = 'completed' WHERE id = ?1")
                .bind(id)
                .execute(&mut *tx)
                .await
                .context("Finish focus session")?;
        }
        tx.commit().await.context("Save focus session")
    }

    pub async fn focus_completed(&self, id: i64) -> Result<bool> {
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM focus_sessions WHERE id = ?1 AND status = 'completed')",
        )
        .bind(id)
        .fetch_one(&self.0)
        .await
        .context("Load focus session status")
    }

    pub async fn discard_focus(&self, id: i64) -> Result<()> {
        sqlx::query("DELETE FROM focus_sessions WHERE id = ?1 AND status = 'active'")
            .bind(id)
            .execute(&self.0)
            .await
            .context("Discard focus session")?;
        Ok(())
    }

    pub async fn focus_history(&self, before: Option<i64>) -> Result<Vec<FocusRecord>> {
        sqlx::query_as(
            "SELECT f.id, p.path AS project_path, f.started_utc_ms, f.status,
                    COALESCE((SELECT SUM(elapsed_ms) FROM focus_segments WHERE session_id = f.id), 0) AS elapsed_ms
             FROM focus_sessions f LEFT JOIN projects p ON p.id = f.project_id
             WHERE f.status != 'active' AND (?1 IS NULL OR f.id < ?1)
             ORDER BY f.id DESC LIMIT 50",
        )
        .bind(before)
        .fetch_all(&self.0)
        .await
        .context("Load focus history")
    }

    pub async fn focus_statistics(&self, now_utc_ms: i64) -> Result<Vec<FocusTotal>> {
        sqlx::query_as(include_str!("focus_statistics.sql"))
            .bind(now_utc_ms)
            .fetch_all(&self.0)
            .await
            .context("Calculate focus statistics")
    }
}
