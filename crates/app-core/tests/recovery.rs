use devdeck_core::App;
use devdeck_terminal::{Launch, SessionState};

#[tokio::test]
async fn persists_a_real_exit_and_prevents_dual_ownership() {
    let root = tempfile::tempdir().unwrap();
    let app = App::open(root.path()).await.unwrap();
    assert!(App::open(root.path()).await.is_err());
    let session = app
        .launch(
            "saved",
            Launch::shell(root.path().to_owned(), "/bin/sh".into()),
        )
        .await
        .unwrap();
    app.engine()
        .input(&session.id, b"exit 12\n".to_vec())
        .await
        .unwrap();
    let mut offset = 0;
    loop {
        let chunk = app.engine().read(&session.id, offset).await.unwrap();
        offset = chunk.offset + chunk.bytes.len() as u64;
        if chunk.finished {
            break;
        }
    }
    app.shutdown().await.unwrap();
    app.close().await.unwrap();

    let app = App::open(root.path()).await.unwrap();
    let saved = app.engine().session(&session.id).unwrap();
    assert_eq!(saved.state, SessionState::Exited);
    assert_eq!(saved.exit_code, Some(12));
    assert_eq!(saved.name, "saved");
}

#[tokio::test]
async fn acknowledged_rename_survives_reopening_without_shutdown() {
    use devdeck_persistence::Store;
    use devdeck_terminal::Session;

    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("devdeck.sqlite");
    let store = Store::open(&path).await.unwrap();
    let mut session = Session::new(
        "original",
        Launch::shell(root.path().into(), "/bin/sh".into()),
    );
    session.state = SessionState::Exited;
    store.save(&session).await.unwrap();
    drop(store);

    let app = App::open(root.path()).await.unwrap();
    app.rename(&session.id, "committed").await.unwrap();
    assert_eq!(app.engine().session(&session.id).unwrap().name, "committed");
    app.close().await.unwrap();

    let reopened = App::open(root.path()).await.unwrap();
    let saved = reopened.engine().session(&session.id).unwrap();
    assert_eq!(saved.name, "committed");
    assert_eq!(saved.state, SessionState::Exited);
}

#[tokio::test]
async fn crash_recovery_through_open_marks_interrupted_sessions_lost_and_issues_fresh_ids() {
    use devdeck_persistence::Store;
    use devdeck_terminal::Session;

    let root = tempfile::tempdir().unwrap();
    let store = Store::open(&root.path().join("devdeck.sqlite"))
        .await
        .unwrap();
    // Rows left by a process that crashed while these terminals were live.
    let mut interrupted = Vec::new();
    for (name, state) in [
        ("starting", SessionState::Starting),
        ("running", SessionState::Running),
    ] {
        let mut session = Session::new(name, Launch::shell(root.path().into(), "/bin/sh".into()));
        session.state = state;
        store.save(&session).await.unwrap();
        interrupted.push(session);
    }
    drop(store);

    let app = App::open(root.path()).await.unwrap();
    for session in &interrupted {
        let recovered = app.engine().session(&session.id).unwrap();
        assert_eq!(recovered.state, SessionState::Lost, "{}", session.name);
        assert!(recovered.pid.is_none());
    }
    // Restart the recovered record the way the desktop's terminal_restart does:
    // a finished record relaunches with its saved name and launch settings.
    let recovered = app.engine().session(&interrupted[1].id).unwrap();
    assert!(recovered.state.finished());
    let fresh = app
        .launch(&recovered.name, recovered.launch.clone())
        .await
        .unwrap();
    assert!(interrupted.iter().all(|session| session.id != fresh.id));
    assert_eq!(fresh.name, "running");
    assert_eq!(fresh.launch.cwd, recovered.launch.cwd);
    assert_eq!(fresh.launch.executable, recovered.launch.executable);
    assert_eq!(fresh.launch.args, recovered.launch.args);
    app.engine()
        .input(&fresh.id, b"exit 3\n".to_vec())
        .await
        .unwrap();
    let mut offset = 0;
    loop {
        let chunk = app.engine().read(&fresh.id, offset).await.unwrap();
        offset = chunk.offset + chunk.bytes.len() as u64;
        if chunk.finished {
            break;
        }
    }
    app.shutdown().await.unwrap();
    app.close().await.unwrap();

    let app = App::open(root.path()).await.unwrap();
    for session in &interrupted {
        assert_eq!(
            app.engine().session(&session.id).unwrap().state,
            SessionState::Lost
        );
    }
    let saved = app.engine().session(&fresh.id).unwrap();
    assert_eq!(saved.state, SessionState::Exited);
    assert_eq!(saved.exit_code, Some(3));
    app.shutdown().await.unwrap();
}

#[tokio::test]
async fn crash_recovery_through_open_marks_all_non_final_sessions_lost_without_process_control() {
    use devdeck_persistence::Store;
    use devdeck_terminal::Session;
    use std::{env, fs, os::unix::fs::PermissionsExt, process::Command};

    const FIXTURE_DIR: &str = "DEVDECK_TEST_CRASH_RECOVERY_FIXTURE_DIR";
    const TEST_NAME: &str =
        "crash_recovery_through_open_marks_all_non_final_sessions_lost_without_process_control";

    // App::open uses the default scope manager. Override PATH only in the test subprocess.
    let Some(fixture_dir) = env::var_os(FIXTURE_DIR) else {
        let fixture = tempfile::tempdir().unwrap();
        let log = fixture.path().join("scope-invocations");
        fs::write(&log, "").unwrap();
        for program in ["systemctl", "systemd-run"] {
            let script = fixture.path().join(program);
            fs::write(
                &script,
                "#!/bin/sh\nprintf '%s %s\\n' \"$0\" \"$*\" >> \"${0%/*}/scope-invocations\"\n",
            )
            .unwrap();
            fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
        }

        let output = Command::new(env::current_exe().unwrap())
            .args(["--exact", TEST_NAME])
            .env(FIXTURE_DIR, fixture.path())
            .env("PATH", fixture.path())
            .output()
            .unwrap();
        let invocations = fs::read_to_string(log).unwrap();
        assert!(
            invocations.is_empty(),
            "unexpected scope calls: {invocations}"
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "recovery subprocess failed: {stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    };

    let data = std::path::Path::new(&fixture_dir);
    let store = Store::open(&data.join("devdeck.sqlite")).await.unwrap();
    let interrupted = [
        SessionState::Creating,
        SessionState::Starting,
        SessionState::Running,
        SessionState::Terminating,
        SessionState::Detached,
    ]
    .map(|state| {
        assert!(!state.finished());
        let mut session = Session::new(
            &format!("{state:?}"),
            Launch::shell(data.into(), "/bin/sh".into()),
        );
        session.state = state;
        if matches!(
            state,
            SessionState::Running | SessionState::Terminating | SessionState::Detached
        ) {
            // Synthetic ownership metadata. The scope unit is derived from the session ID.
            session.pid = Some(i32::MAX as u32);
            session.process_group = Some(i32::MAX);
        }
        session
    });
    store.save_all(&interrupted).await.unwrap();
    drop(store);

    let app = App::open(data).await.unwrap();
    let persisted = app.history_page(None).await.unwrap();
    for session in &interrupted {
        let recovered = app.engine().session(&session.id).unwrap();
        assert_eq!(recovered.state, SessionState::Lost, "{}", session.name);
        let saved = persisted.iter().find(|saved| saved.id == session.id);
        assert_eq!(
            saved.map(|saved| saved.state),
            Some(SessionState::Lost),
            "{}",
            session.name
        );
    }
    app.close().await.unwrap();

    let reopened = App::open(data).await.unwrap();
    for session in &interrupted {
        let recovered = reopened.engine().session(&session.id).unwrap();
        assert_eq!(recovered.state, SessionState::Lost, "{}", session.name);
    }
    reopened.close().await.unwrap();
}

#[tokio::test]
async fn all_completed_history_stays_listable_and_restartable_after_reopen() {
    use devdeck_persistence::Store;
    use devdeck_terminal::Session;

    let root = tempfile::tempdir().unwrap();
    let store = Store::open(&root.path().join("devdeck.sqlite"))
        .await
        .unwrap();
    let history: Vec<_> = (1..=51)
        .map(|index| {
            let mut session = Session::new(
                &format!("history {index}"),
                Launch::shell(root.path().into(), "/bin/sh".into()),
            );
            session.created_at = index;
            session.last_activity = index;
            session.state = SessionState::Exited;
            session
        })
        .collect();
    store.save_all(&history).await.unwrap();
    drop(store);

    let app = App::open(root.path()).await.unwrap();
    let listed = app.engine().list();
    assert_eq!(listed.len(), 51);
    // Newest first, as the desktop shows it; the oldest record is the 51st.
    let oldest = &listed[50];
    assert_eq!(oldest.id, history[0].id);
    assert_eq!(app.history_page(None).await.unwrap().len(), 50);

    // Restart it the way the desktop's terminal_restart does.
    let previous = app.engine().session(&oldest.id).unwrap();
    assert!(previous.state.finished());
    let fresh = app
        .launch(&previous.name, previous.launch.clone())
        .await
        .unwrap();
    assert!(history.iter().all(|session| session.id != fresh.id));
    assert_eq!(fresh.name, "history 1");
    app.engine()
        .input(&fresh.id, b"exit 4\n".to_vec())
        .await
        .unwrap();
    let mut offset = 0;
    loop {
        let chunk = app.engine().read(&fresh.id, offset).await.unwrap();
        offset = chunk.offset + chunk.bytes.len() as u64;
        if chunk.finished {
            break;
        }
    }
    app.shutdown().await.unwrap();
    app.close().await.unwrap();

    let app = App::open(root.path()).await.unwrap();
    assert_eq!(app.engine().list().len(), 52);
    let saved = app.engine().session(&fresh.id).unwrap();
    assert_eq!(
        (saved.state, saved.exit_code),
        (SessionState::Exited, Some(4))
    );
    app.shutdown().await.unwrap();
}
