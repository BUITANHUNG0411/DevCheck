use devdeck_persistence::{RunProfileRecord, Store};
use sqlx::{Connection, SqliteConnection, migrate::Migrate, sqlite::SqliteConnectOptions};

#[tokio::test]
async fn profiles_survive_reopen_and_preserve_existing_projects_from_v3() {
    let root = tempfile::tempdir().unwrap();
    for upgrade in [false, true] {
        let path = root.path().join(format!("profiles-{upgrade}.sqlite"));
        if upgrade {
            let mut db = SqliteConnection::connect_with(
                &SqliteConnectOptions::new()
                    .filename(&path)
                    .create_if_missing(true),
            )
            .await
            .unwrap();
            db.ensure_migrations_table().await.unwrap();
            for migration in sqlx::migrate!().iter().filter(|m| m.version <= 3) {
                db.apply(migration).await.unwrap();
            }
            sqlx::query("INSERT INTO projects VALUES (42, '/work/one')")
                .execute(&mut db)
                .await
                .unwrap();
        }
        let store = Store::open(&path).await.unwrap();
        let project = store.register_project("/work/one").await.unwrap();
        if upgrade {
            assert_eq!(project.id, 42);
        }
        let other = store.register_project("/work/two").await.unwrap();
        let args = vec!["a b".into(), "\"'".into(), "".into(), "ฟ้า".into()];
        store
            .save_run_profile(
                project.id,
                RunProfileRecord {
                    name: "Compile".into(),
                    executable: "/opt/my tool".into(),
                    args: args.clone(),
                    directory: "sub".into(),
                },
            )
            .await
            .unwrap();
        drop(store);

        let store = Store::open(&path).await.unwrap();
        let profiles = store.run_profiles(project.id).await.unwrap();
        assert_eq!(profiles.len(), 1);
        assert_eq!(profiles[0].name, "Compile");
        assert_eq!(profiles[0].executable, "/opt/my tool");
        assert_eq!(profiles[0].directory, "sub");
        assert_eq!(profiles[0].args, args);
        assert!(
            store
                .run_profile(other.id, "Compile")
                .await
                .unwrap()
                .is_none()
        );
        store
            .delete_run_profile(project.id, "Compile")
            .await
            .unwrap();
        assert!(store.run_profiles(project.id).await.unwrap().is_empty());
    }
}
