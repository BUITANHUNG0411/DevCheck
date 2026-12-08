use devdeck_persistence::Store;
use devdeck_terminal::{Engine, Launch, Session, SessionState};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};

#[tokio::test]
async fn interrupted_rows_are_marked_lost_after_reopening() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("test.sqlite");
    let store = Store::open(&path).await.unwrap();
    let mut interrupted = Session::new(
        "interrupted",
        Launch::shell(root.path().into(), "/bin/sh".into()),
    );
    interrupted.state = SessionState::Running;
    interrupted.pid = Some(1234);
    store.save(&interrupted).await.unwrap();
    drop(store);
    let store = Store::open(&path).await.unwrap();
    let sessions = store.recover().await.unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].state, SessionState::Lost);
    assert_eq!(sessions[0].pid, Some(1234));
    assert_eq!(store.recover().await.unwrap()[0].state, SessionState::Lost);
}

#[tokio::test]
async fn upgrades_legacy_rows_and_creates_versioned_fresh_schema() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("legacy.sqlite");
    let mut legacy = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(&path)
            .create_if_missing(true),
    )
    .await
    .unwrap();
    sqlx::raw_sql(include_str!("../migrations/0001_terminal_sessions.sql"))
        .execute(&mut legacy)
        .await
        .unwrap();
    // A legacy database has already recorded migration 0001. Without its ledger row,
    // Store::open would correctly try to apply 0001 again and fail on the existing table.
    let migration = sqlx::migrate!()
        .iter()
        .find(|migration| migration.version == 1)
        .unwrap();
    sqlx::query(
        "CREATE TABLE _sqlx_migrations (
            version BIGINT PRIMARY KEY,
            description TEXT NOT NULL,
            installed_on TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
            success BOOLEAN NOT NULL,
            checksum BLOB NOT NULL,
            execution_time BIGINT NOT NULL
        )",
    )
    .execute(&mut legacy)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time)
         VALUES (?1, ?2, TRUE, ?3, 0)",
    )
    .bind(migration.version)
    .bind(migration.description.as_ref())
    .bind(migration.checksum.as_ref())
    .execute(&mut legacy)
    .await
    .unwrap();
    let old = Session::new(
        "legacy",
        Launch::shell(root.path().into(), "/bin/sh".into()),
    );
    let metadata = serde_json::to_string(&old).unwrap();
    sqlx::query("INSERT INTO terminal_sessions (id, state, created_at, metadata) VALUES (?1, 'creating', ?2, ?3)")
        .bind(&old.id)
        .bind(old.created_at as i64)
        .bind(metadata)
        .execute(&mut legacy)
        .await
        .unwrap();
    sqlx::query("PRAGMA ignore_check_constraints = ON")
        .execute(&mut legacy)
        .await
        .unwrap();
    sqlx::query(r#"INSERT INTO terminal_sessions (id, state, created_at, metadata) VALUES ('bad-json', 'running', 0, '{'), ('bad-id', 'running', 0, '{"id":"different","state":"running","createdAt":0}')"#)
        .execute(&mut legacy)
        .await
        .unwrap();
    drop(legacy);

    let store = Store::open(&path).await.unwrap();
    let mut raw = SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&path))
        .await
        .unwrap();
    let upgraded_version: i64 =
        sqlx::query_scalar("SELECT metadata_version FROM terminal_sessions WHERE id = ?1")
            .bind(&old.id)
            .fetch_one(&mut raw)
            .await
            .unwrap();
    assert_eq!(upgraded_version, 1);
    drop(raw);
    let recovered = store.recover().await.unwrap();
    assert_eq!(recovered.len(), 1);
    assert_eq!(recovered[0].id, old.id);
    assert_eq!(recovered[0].state, SessionState::Lost);
    let incompatible: Vec<(String, String, i64)> = sqlx::query_as(
        "SELECT id, metadata, metadata_version FROM terminal_sessions
         WHERE id IN ('bad-id', 'bad-json') ORDER BY id",
    )
    .fetch_all(
        &mut SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&path))
            .await
            .unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(
        incompatible,
        [
            (
                "bad-id".into(),
                r#"{"id":"different","state":"running","createdAt":0}"#.into(),
                1
            ),
            ("bad-json".into(), "{".into(), 1),
        ]
    );
    store.save(&recovered[0]).await.unwrap();

    let fresh_path = root.path().join("fresh.sqlite");
    let fresh = Store::open(&fresh_path).await.unwrap();
    let fresh_session = Session::new("fresh", Launch::shell(root.path().into(), "/bin/sh".into()));
    fresh.save(&fresh_session).await.unwrap();
    let fresh_store = Store::open(&fresh_path).await.unwrap();
    assert_eq!(fresh_store.recover().await.unwrap()[0].id, fresh_session.id);
    let mut raw =
        SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&fresh_path))
            .await
            .unwrap();
    let fresh_version: i64 =
        sqlx::query_scalar("SELECT metadata_version FROM terminal_sessions WHERE id = ?1")
            .bind(&fresh_session.id)
            .fetch_one(&mut raw)
            .await
            .unwrap();
    assert_eq!(fresh_version, 2);
}

#[tokio::test]
async fn failed_batch_write_rolls_back_every_row() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("write-failure.sqlite");
    let store = Store::open(&path).await.unwrap();
    let mut raw = SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&path))
        .await
        .unwrap();
    sqlx::query("CREATE TRIGGER reject_session BEFORE INSERT ON terminal_sessions WHEN NEW.id = 'reject' BEGIN SELECT RAISE(ABORT, 'injected write failure'); END")
        .execute(&mut raw)
        .await
        .unwrap();
    drop(raw);
    let launch = Launch::shell(root.path().into(), "/bin/sh".into());
    let mut first = Session::new("first", launch.clone());
    first.id = "first".into();
    let mut rejected = Session::new("rejected", launch);
    rejected.id = "reject".into();
    assert!(store.save_all(&[first, rejected]).await.is_err());
    assert!(store.recover().await.unwrap().is_empty());
}

#[tokio::test]
async fn invalid_rows_do_not_hide_valid_rows_or_get_deleted() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("invalid-row.sqlite");
    let store = Store::open(&path).await.unwrap();
    let valid = Session::new("valid", Launch::shell(root.path().into(), "/bin/sh".into()));
    store.save(&valid).await.unwrap();

    let mut raw = SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&path))
        .await
        .unwrap();
    sqlx::query("PRAGMA ignore_check_constraints = ON")
        .execute(&mut raw)
        .await
        .unwrap();
    sqlx::query("INSERT INTO terminal_sessions (id, state, created_at, metadata, metadata_version) VALUES ('invalid', 'running', 0, '{', 2), ('future', 'running', 0, '{\"id\":\"future\",\"state\":\"running\",\"createdAt\":0}', 99)")
        .execute(&mut raw)
        .await
        .unwrap();
    drop(raw);

    let recovered = store.recover().await.unwrap();
    assert_eq!(recovered.len(), 1);
    assert_eq!(recovered[0].id, valid.id);
    let mut raw = SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&path))
        .await
        .unwrap();
    let invalid_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM terminal_sessions WHERE id IN ('invalid', 'future')",
    )
    .fetch_one(&mut raw)
    .await
    .unwrap();
    assert_eq!(invalid_count, 2);
}

#[tokio::test]
async fn recovered_history_and_new_session_have_distinct_ids() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("restart.sqlite");
    let store = Store::open(&path).await.unwrap();
    let old = Session::new("old", Launch::shell(root.path().into(), "/bin/sh".into()));
    store.save(&old).await.unwrap();
    drop(store);

    let store = Store::open(&path).await.unwrap();
    let history = store.recover().await.unwrap();
    let (engine, _) = Engine::new(history);
    let fresh = engine
        .register("fresh", Launch::shell(root.path().into(), "/bin/sh".into()))
        .unwrap();
    assert_ne!(fresh.id, old.id);
    assert_eq!(engine.list().len(), 2);
}

#[tokio::test]
async fn failed_lost_update_rolls_back_recovery() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("recovery-failure.sqlite");
    let store = Store::open(&path).await.unwrap();
    let launch = Launch::shell(root.path().into(), "/bin/sh".into());
    let mut first = Session::new("first", launch.clone());
    first.created_at = 2;
    first.state = SessionState::Running;
    let mut rejected = Session::new("rejected", launch);
    rejected.created_at = 1;
    rejected.state = SessionState::Starting;
    store.save_all(&[first, rejected]).await.unwrap();

    let mut raw = SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&path))
        .await
        .unwrap();
    let original: Vec<(String, String, i64)> = sqlx::query_as(
        "SELECT state, metadata, metadata_version FROM terminal_sessions ORDER BY id",
    )
    .fetch_all(&mut raw)
    .await
    .unwrap();
    sqlx::query("CREATE TRIGGER reject_lost BEFORE UPDATE ON terminal_sessions WHEN NEW.state = 'lost' AND OLD.state = 'starting' BEGIN SELECT RAISE(ABORT, 'injected recovery failure'); END")
        .execute(&mut raw)
        .await
        .unwrap();

    let error = store.recover().await.unwrap_err();
    assert!(format!("{error:#}").contains("injected recovery failure"));
    let remaining: Vec<(String, String, i64)> = sqlx::query_as(
        "SELECT state, metadata, metadata_version FROM terminal_sessions ORDER BY id",
    )
    .fetch_all(&mut raw)
    .await
    .unwrap();
    assert_eq!(remaining, original);
    sqlx::query("DROP TRIGGER reject_lost")
        .execute(&mut raw)
        .await
        .unwrap();
    assert!(
        store
            .recover()
            .await
            .unwrap()
            .iter()
            .all(|session| session.state == SessionState::Lost)
    );
}

#[tokio::test]
async fn recovery_loads_all_completed_history_and_unfinished_sessions() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("paged.sqlite");
    let store = Store::open(&path).await.unwrap();
    let launch = Launch::shell(root.path().into(), "/bin/sh".into());
    let mut rows = Vec::new();
    for index in 0..173 {
        let mut session = Session::new("history", launch.clone());
        session.id = format!("{index:03}");
        session.created_at = 1;
        session.state = if index < 70 {
            SessionState::Running
        } else {
            SessionState::Exited
        };
        rows.push(session);
    }
    store.save_all(&rows).await.unwrap();
    let mut raw = SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&path))
        .await
        .unwrap();
    sqlx::query("UPDATE terminal_sessions SET metadata_version = 99 WHERE id IN ('170', '120')")
        .execute(&mut raw)
        .await
        .unwrap();

    let recovered = store.recover().await.unwrap();
    assert_eq!(
        recovered
            .iter()
            .filter(|session| session.state == SessionState::Lost)
            .count(),
        70
    );
    assert_eq!(
        recovered
            .iter()
            .filter(|session| session.state == SessionState::Exited)
            .count(),
        // Every valid completed record (103 exited rows minus the two invalid ids):
        // recovery keeps the desktop's whole history reachable through the engine.
        101
    );

    let first = store.history_page(None).await.unwrap();
    let second = store.history_page(first.last()).await.unwrap();
    let third = store.history_page(second.last()).await.unwrap();
    let fourth = store.history_page(third.last()).await.unwrap();
    assert_eq!(
        [first.len(), second.len(), third.len(), fourth.len()],
        [50, 50, 50, 21]
    );
    assert!(store.history_page(fourth.last()).await.unwrap().is_empty());
    let ids: Vec<_> = first
        .into_iter()
        .chain(second)
        .chain(third)
        .chain(fourth)
        .map(|session| session.id)
        .collect();
    let expected: Vec<_> = (0..173)
        .rev()
        .filter(|index| ![170, 120].contains(index))
        .map(|index| format!("{index:03}"))
        .collect();
    assert_eq!(ids, expected);
}

#[tokio::test]
async fn recovery_skips_invalid_utf8_at_a_page_boundary() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("invalid-utf8.sqlite");
    let store = Store::open(&path).await.unwrap();
    let launch = Launch::shell(root.path().into(), "/bin/sh".into());
    let mut rows = Vec::new();
    for id in (0..49)
        .map(|index| format!("b{index:02}"))
        .chain(["a".into()])
    {
        let mut session = Session::new("history", launch.clone());
        session.id = id;
        session.created_at = 1;
        session.state = SessionState::Exited;
        rows.push(session);
    }
    store.save_all(&rows).await.unwrap();
    let mut raw = SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&path))
        .await
        .unwrap();
    // At the same timestamp, a + 0xFF sorts between the 49 b-prefixed ids and a.
    sqlx::query("PRAGMA ignore_check_constraints = ON")
        .execute(&mut raw)
        .await
        .unwrap();
    sqlx::query("INSERT INTO terminal_sessions (id, state, created_at, metadata) VALUES (CAST(X'61FF' AS TEXT), 'exited', 1, '{}')")
        .execute(&mut raw)
        .await
        .unwrap();

    let recovered = store.recover().await.unwrap();
    assert_eq!(recovered.len(), 50);
    assert_eq!(recovered.last().unwrap().id, "a");
    let history = store.history_page(None).await.unwrap();
    assert_eq!(history.last().unwrap().id, "a");
    let retained: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM terminal_sessions WHERE CAST(id AS BLOB) = X'61FF'",
    )
    .fetch_one(&mut raw)
    .await
    .unwrap();
    assert_eq!(retained, 1);
}
