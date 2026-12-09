use devdeck_persistence::Store;
use sqlx::{Connection, SqliteConnection, migrate::Migrate, sqlite::SqliteConnectOptions};

#[tokio::test]
async fn headless_migrates_existing_projects_and_recovers_only_in_flight_attempts() {
    let root = tempfile::tempdir().unwrap();
    let db = root.path().join("previous.sqlite");
    {
        let mut connection = SqliteConnection::connect_with(
            &SqliteConnectOptions::new()
                .filename(&db)
                .create_if_missing(true),
        )
        .await
        .unwrap();
        connection.ensure_migrations_table().await.unwrap();
        for migration in sqlx::migrate!()
            .iter()
            .filter(|migration| migration.version < 6)
        {
            connection.apply(migration).await.unwrap();
        }
        sqlx::query("INSERT INTO projects (id, path) VALUES (1, '/fixture')")
            .execute(&mut connection)
            .await
            .unwrap();
        connection.close().await.unwrap();
    }
    let store = Store::open(&db).await.unwrap();
    assert_eq!(store.project(1).await.unwrap().unwrap().path, "/fixture");
    let first = store
        .start_headless(1, "codex", "fixture-base")
        .await
        .unwrap();
    store.finish_headless(first, "denied").await.unwrap();
    let second = store
        .start_headless(1, "antigravity", "fixture-base")
        .await
        .unwrap();
    drop(store);
    let reopened = Store::open(&db).await.unwrap();
    reopened.recover_headless().await.unwrap();
    let attempts = reopened.headless_attempts(1).await.unwrap();
    assert_eq!(
        (attempts[0].id, attempts[0].state.as_str()),
        (second, "interrupted")
    );
    assert_eq!(
        (attempts[1].id, attempts[1].state.as_str()),
        (first, "denied")
    );
    assert!(reopened.finish_headless(second, "succeeded").await.is_err());
}
