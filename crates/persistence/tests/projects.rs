use devdeck_persistence::Store;
use sqlx::{Connection, SqliteConnection, migrate::Migrate, sqlite::SqliteConnectOptions};

#[tokio::test]
async fn projects_persist_in_fresh_and_upgraded_v2_databases() {
    let root = tempfile::tempdir().unwrap();
    for upgrade in [false, true] {
        let path = root.path().join(format!("projects-{upgrade}.sqlite"));
        if upgrade {
            let mut database = SqliteConnection::connect_with(
                &SqliteConnectOptions::new()
                    .filename(&path)
                    .create_if_missing(true),
            )
            .await
            .unwrap();
            database.ensure_migrations_table().await.unwrap();
            for migration in sqlx::migrate!().iter().filter(|m| m.version <= 2) {
                database.apply(migration).await.unwrap();
            }
            sqlx::query("INSERT INTO application_settings VALUES ('theme', '\"dark\"')")
                .execute(&mut database)
                .await
                .unwrap();
        }
        let store = Store::open(&path).await.unwrap();
        assert!(store.projects().await.unwrap().is_empty());
        let saved = store.register_project("/work/example").await.unwrap();
        drop(store);
        let store = Store::open(&path).await.unwrap();
        assert_eq!(
            store.projects().await.unwrap(),
            std::slice::from_ref(&saved)
        );
        assert_eq!(store.project(saved.id).await.unwrap(), Some(saved));
        if upgrade {
            let mut database =
                SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&path))
                    .await
                    .unwrap();
            let theme: String =
                sqlx::query_scalar("SELECT value FROM application_settings WHERE key = 'theme'")
                    .fetch_one(&mut database)
                    .await
                    .unwrap();
            assert_eq!(theme, "\"dark\"");
        }
    }
}
