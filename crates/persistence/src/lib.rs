use anyhow::{Context, Result};
use devdeck_terminal::{Session, SessionState};
use sqlx::{
    Either, QueryBuilder, Row, Sqlite, SqliteConnection, SqlitePool,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteRow},
};
use std::{path::Path, time::Duration};

const HISTORY_PAGE_SIZE: usize = 50;

#[derive(Clone)]
pub struct Store(SqlitePool);

#[derive(Clone, Debug, PartialEq, Eq, sqlx::FromRow)]
pub struct ProjectRecord {
    pub id: i64,
    pub path: String,
}

mod focus;
mod headless;
mod headless_patches;
mod headless_tasks;
mod profiles;
pub use focus::{FocusRecord, FocusSegment, FocusTotal};
pub use headless::HeadlessAttempt;
pub use headless_patches::HeadlessPatch;
pub use headless_tasks::HeadlessTask;
pub use profiles::RunProfileRecord;

impl Store {
    pub async fn open(path: &Path) -> Result<Self> {
        let options = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .foreign_keys(true)
            .journal_mode(SqliteJournalMode::Wal)
            .busy_timeout(Duration::from_secs(5));
        let pool = SqlitePoolOptions::new()
            .max_connections(2)
            .connect_with(options)
            .await?;
        sqlx::migrate!().run(&pool).await?;
        Ok(Self(pool))
    }

    pub async fn register_project(&self, path: &str) -> Result<ProjectRecord> {
        // The unique index and UPSERT resolve concurrent registrations in SQLite.
        sqlx::query_as(
            "INSERT INTO projects (path) VALUES (?1)
             ON CONFLICT(path) DO UPDATE SET path = excluded.path
             RETURNING id, path",
        )
        .bind(path)
        .fetch_one(&self.0)
        .await
        .context("Save project")
    }

    pub async fn projects(&self) -> Result<Vec<ProjectRecord>> {
        sqlx::query_as("SELECT id, path FROM projects ORDER BY path")
            .fetch_all(&self.0)
            .await
            .context("List registered projects")
    }

    pub async fn project(&self, id: i64) -> Result<Option<ProjectRecord>> {
        sqlx::query_as("SELECT id, path FROM projects WHERE id = ?1")
            .bind(id)
            .fetch_optional(&self.0)
            .await
            .context("Read registered project")
    }

    pub async fn save(&self, session: &Session) -> Result<()> {
        Self::write(&mut *self.0.acquire().await?, session).await
    }

    pub async fn save_all(&self, sessions: &[Session]) -> Result<()> {
        let mut tx = self.0.begin().await?;
        for session in sessions {
            Self::write(&mut tx, session).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Recovers every interrupted session and loads all previously completed history.
    /// Invalid rows are skipped and retained on disk.
    pub async fn recover(&self) -> Result<Vec<Session>> {
        let mut tx = self.0.begin().await?;
        let mut sessions = Vec::new();
        let mut cursor: Option<(i64, String)> = None;
        loop {
            let page = Self::page(
                &mut tx,
                true,
                cursor.as_ref().map(|(time, id)| (*time, id.as_str())),
            )
            .await
            .context("Load completed terminal history")?;
            let exhausted = page.len() < HISTORY_PAGE_SIZE;
            if let Some(last) = page.last() {
                cursor = Some((last.created_at as i64, last.id.clone()));
            }
            sessions.extend(page);
            if exhausted {
                break;
            }
        }
        let mut cursor: Option<(i64, String)> = None;
        loop {
            let mut page = Self::page(
                &mut tx,
                false,
                cursor.as_ref().map(|(time, id)| (*time, id.as_str())),
            )
            .await
            .context("Load interrupted terminal sessions")?;
            let Some(last) = page.last() else {
                break;
            };
            cursor = Some((last.created_at as i64, last.id.clone()));
            for session in &mut page {
                session.state = SessionState::Lost;
                session.error = Some("DevDeck restarted and no longer owns this PTY. Start a fresh shell to continue.".into());
                Self::write(&mut tx, session)
                    .await
                    .with_context(|| format!("Mark interrupted terminal {} as lost", session.id))?;
            }
            sessions.extend(page);
        }
        tx.commit().await.context("Commit terminal recovery")?;
        sessions.sort_unstable_by(|a, b| (b.created_at, &b.id).cmp(&(a.created_at, &a.id)));
        Ok(sessions)
    }

    /// Loads up to 50 completed sessions, newest first. Pass the last session of a page
    /// to fetch the next one.
    pub async fn history_page(&self, after: Option<&Session>) -> Result<Vec<Session>> {
        let cursor = after
            .map(|session| {
                i64::try_from(session.created_at)
                    .map(|created_at| (created_at, session.id.as_str()))
            })
            .transpose()
            .context("Invalid terminal history cursor")?;
        Self::page(&mut *self.0.acquire().await?, true, cursor)
            .await
            .context("Load completed terminal history")
    }

    async fn page(
        connection: &mut SqliteConnection,
        finished: bool,
        after: Option<(i64, &str)>,
    ) -> Result<Vec<Session>> {
        let mut cursor = after.map(|(time, id)| (time, Either::Left(id)));
        let mut sessions = Vec::with_capacity(HISTORY_PAGE_SIZE);
        while sessions.len() < HISTORY_PAGE_SIZE {
            let mut query = QueryBuilder::<Sqlite>::new(
                "SELECT id, CAST(id AS BLOB) AS id_bytes, state, created_at, metadata_version, metadata
                 FROM terminal_sessions WHERE ",
            );
            query.push(if finished {
                "state IN ('exited', 'failed', 'terminated', 'lost')"
            } else {
                "state IN ('creating', 'starting', 'running', 'terminating', 'detached')"
            });
            // Bind the cursor bytes as SQLite TEXT to retain the history index's
            // ordering, including ids that Rust cannot decode as UTF-8.
            if let Some((created_at, id)) = &cursor {
                query
                    .push(" AND (created_at, id) < (")
                    .push_bind(*created_at)
                    .push(", CAST(");
                match id {
                    Either::Left(text) => query.push_bind(*text),
                    Either::Right(bytes) => query.push_bind(bytes),
                };
                query.push(" AS TEXT))");
            }
            let limit = HISTORY_PAGE_SIZE - sessions.len();
            query
                .push(" ORDER BY created_at DESC, id DESC LIMIT ")
                .push_bind(limit as i64);
            let rows = query.build().fetch_all(&mut *connection).await?;
            let Some(last) = rows.last() else {
                break;
            };
            cursor = Some((
                last.try_get("created_at")?,
                Either::Right(last.try_get::<Vec<u8>, _>("id_bytes")?),
            ));
            let exhausted = rows.len() < limit;
            sessions.extend(rows.iter().filter_map(decode_session));
            if exhausted {
                break;
            }
        }
        Ok(sessions)
    }

    async fn write(connection: &mut SqliteConnection, session: &Session) -> Result<()> {
        sqlx::query(
            "INSERT INTO terminal_sessions (id, state, created_at, metadata, metadata_version)
             VALUES (json_extract(?1, '$.id'), json_extract(?1, '$.state'), json_extract(?1, '$.createdAt'), ?1, 2)
             ON CONFLICT(id) DO UPDATE SET state = excluded.state, metadata = excluded.metadata,
                 metadata_version = excluded.metadata_version",
        )
        .bind(serde_json::to_string(session)?)
        .execute(connection)
        .await?;
        Ok(())
    }
}

fn decode_session(row: &SqliteRow) -> Option<Session> {
    let id: String = row.try_get("id").ok()?;
    let state: String = row.try_get("state").ok()?;
    let created_at: i64 = row.try_get("created_at").ok()?;
    let version: i64 = row.try_get("metadata_version").ok()?;
    let metadata: String = row.try_get("metadata").ok()?;
    if !(1..=2).contains(&version) {
        return None;
    }
    let session: Session = serde_json::from_str(&metadata).ok()?;
    (session.id == id
        && session_state_name(session.state) == state
        && u64::try_from(created_at).ok() == Some(session.created_at))
    .then_some(session)
}

fn session_state_name(state: SessionState) -> &'static str {
    match state {
        SessionState::Creating => "creating",
        SessionState::Starting => "starting",
        SessionState::Running => "running",
        SessionState::Exited => "exited",
        SessionState::Failed => "failed",
        SessionState::Terminating => "terminating",
        SessionState::Terminated => "terminated",
        SessionState::Detached => "detached",
        SessionState::Lost => "lost",
    }
}
