use anyhow::Result;
use devdeck_terminal::{Session, SessionState};
use sqlx::{
    SqliteConnection, SqlitePool,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions},
};
use std::{path::Path, time::Duration};

#[derive(Clone)]
pub struct Store(SqlitePool);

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

    pub async fn recover(&self) -> Result<Vec<Session>> {
        let mut tx = self.0.begin().await?;
        let rows: Vec<String> = sqlx::query_scalar(
            "SELECT metadata FROM terminal_sessions ORDER BY created_at DESC, id DESC",
        )
        .fetch_all(&mut *tx)
        .await?;
        let mut sessions = Vec::with_capacity(rows.len());
        for row in rows {
            let mut session: Session = serde_json::from_str(&row)?;
            if !session.state.finished() {
                session.state = SessionState::Lost;
                session.error = Some("DevDeck restarted and no longer owns this PTY. Start a fresh shell to continue.".into());
                Self::write(&mut tx, &session).await?;
            }
            sessions.push(session);
        }
        tx.commit().await?;
        Ok(sessions)
    }

    async fn write(connection: &mut SqliteConnection, session: &Session) -> Result<()> {
        sqlx::query(
            "INSERT INTO terminal_sessions (id, state, created_at, metadata)
             VALUES (json_extract(?1, '$.id'), json_extract(?1, '$.state'), json_extract(?1, '$.createdAt'), ?1)
             ON CONFLICT(id) DO UPDATE SET state = excluded.state, metadata = excluded.metadata",
        )
        .bind(serde_json::to_string(session)?)
        .execute(connection)
        .await?;
        Ok(())
    }
}
