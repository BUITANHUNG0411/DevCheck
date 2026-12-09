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

#[tokio::test]
async fn scheduler_migrates_v6_and_preserves_unscheduled_attempts() {
    let root = tempfile::tempdir().unwrap();
    let db = root.path().join("scheduler.sqlite");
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
        .filter(|migration| migration.version < 7)
    {
        connection.apply(migration).await.unwrap();
    }
    sqlx::query("INSERT INTO projects (id, path) VALUES (1, '/fixture')")
        .execute(&mut connection)
        .await
        .unwrap();
    sqlx::query("INSERT INTO headless_attempts VALUES (1, 1, 'codex', 'original', 'succeeded')")
        .execute(&mut connection)
        .await
        .unwrap();
    connection.close().await.unwrap();

    let store = Store::open(&db).await.unwrap();
    store.recover_headless().await.unwrap();
    let task = store
        .save_headless_task(1, None, "new task", &[])
        .await
        .unwrap();
    store.queue_headless_task(task, 0).await.unwrap();
    let id = store
        .claim_headless(1, Some(task), "codex", "new")
        .await
        .unwrap();
    store.finish_headless(id, "succeeded").await.unwrap();
    let attempts = store.headless_attempts(1).await.unwrap();
    assert_eq!(attempts[0].task_id, Some(task));
    assert_eq!(attempts[1].id, 1);
    assert_eq!(attempts[1].task_id, None);
    assert_eq!(attempts[1].base, "original");
    assert_eq!(attempts[1].state, "succeeded");
    assert!(store.mark_headless_applied(1).await.is_err());
}

#[tokio::test]
async fn scheduler_migrates_v7_queue_and_keeps_reapproved_positions() {
    let root = tempfile::tempdir().unwrap();
    let db = root.path().join("queue.sqlite");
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
        .filter(|migration| migration.version < 8)
    {
        connection.apply(migration).await.unwrap();
    }
    sqlx::query("INSERT INTO projects (id, path) VALUES (1, '/first'), (2, '/second')")
        .execute(&mut connection)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO headless_tasks (id, project_id, name, state)
         VALUES (4, 2, 'second', 'queued'), (1, 1, 'first', 'queued'), (3, 1, 'running', 'running')",
    )
    .execute(&mut connection)
    .await
    .unwrap();
    connection.close().await.unwrap();

    let store = Store::open(&db).await.unwrap();
    assert_eq!(store.recover_headless().await.unwrap(), [(1, 1), (2, 4)]);
    assert_eq!(
        store.headless_tasks(1).await.unwrap()[1].state,
        "interrupted"
    );

    let new = store.save_headless_task(1, None, "new", &[]).await.unwrap();
    store.queue_headless_task(new, 0).await.unwrap();
    store.queue_headless_task(1, 0).await.unwrap();
    assert_eq!(
        store.recover_headless().await.unwrap(),
        [(1, 1), (2, 4), (1, new)]
    );
    store.cancel_queued_headless_task(2, 4).await.unwrap();
    assert_eq!(store.recover_headless().await.unwrap(), [(1, 1), (1, new)]);
}

#[tokio::test]
async fn standalone_queue_migration_preserves_linked_attempts_and_recovers_queued_rows() {
    let root = tempfile::tempdir().unwrap();
    let db = root.path().join("queued-attempts.sqlite");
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
        .filter(|migration| migration.version < 9)
    {
        connection.apply(migration).await.unwrap();
    }
    sqlx::raw_sql(
        "INSERT INTO projects (id, path) VALUES (1, '/fixture');
         INSERT INTO headless_tasks (id, project_id, name, state) VALUES (2, 1, 'original', 'produced');
         INSERT INTO headless_attempts (id, project_id, task_id, provider, base, state)
         VALUES (3, 1, 2, 'codex', 'original-base', 'succeeded');",
    )
    .execute(&mut connection)
    .await
    .unwrap();
    connection.close().await.unwrap();

    let store = Store::open(&db).await.unwrap();
    let running = store
        .queue_headless_attempt(1, "codex", "running-base")
        .await
        .unwrap();
    store.claim_headless_attempt(running).await.unwrap();
    assert!(store.claim_headless_attempt(running).await.is_err());
    assert!(store.cancel_queued_headless_attempt(running).await.is_err());
    let queued = store
        .queue_headless_attempt(1, "codex", "queued-base")
        .await
        .unwrap();
    assert_eq!(store.headless_attempts(1).await.unwrap()[0].state, "queued");
    drop(store);

    let reopened = Store::open(&db).await.unwrap();
    assert!(reopened.recover_headless().await.unwrap().is_empty());
    let attempts = reopened.headless_attempts(1).await.unwrap();
    assert_eq!(attempts.len(), 3);
    assert_eq!(
        (attempts[0].id, attempts[0].state.as_str()),
        (queued, "interrupted")
    );
    assert_eq!(
        (attempts[1].id, attempts[1].state.as_str()),
        (running, "interrupted")
    );
    assert_eq!(
        (
            attempts[2].id,
            attempts[2].task_id,
            attempts[2].base.as_str()
        ),
        (3, Some(2), "original-base")
    );
    reopened.mark_headless_applied(3).await.unwrap();
    assert!(reopened.claim_headless_attempt(queued).await.is_err());
}
