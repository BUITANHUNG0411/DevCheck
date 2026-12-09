use super::*;

/// A run that errors after the sandbox stops (here: an unreadable policy mark) must not
/// leave the durable attempt `running` with no supervisor.
#[tokio::test]
async fn headless_run_error_settles_attempt_as_interrupted() {
    let TestApp {
        root: _root,
        app,
        project,
        ..
    } = test_app().await;
    let python = "pass";
    let approval = app
        .prepare_headless_with(&project, AiProvider::Codex, fake(python.into()))
        .await
        .unwrap();
    {
        let pending = app.headless.state.lock().unwrap();
        let root = &pending.pending.as_ref().unwrap().root;
        // A directory where the policy file is expected makes the outcome read fail.
        fs::create_dir(root.path().join("broker/denied")).unwrap();
    }
    app.approve_headless(&approval.token, "error fixture".into())
        .await
        .unwrap();
    assert_eq!(state(&app, &project).await, "interrupted");
    app.close().await.unwrap();
}

/// A transiently rejected outcome write is retried before the slot is released.
#[tokio::test]
async fn headless_outcome_write_retries_transient_rejection() {
    let TestApp {
        root: _root,
        app,
        project,
        ..
    } = test_app().await;
    app.headless.state.lock().unwrap().settle_faults = 2;
    let approval = app
        .prepare_headless_with(
            &project,
            AiProvider::Codex,
            fake(format!("print({:?}, end='', flush=True)", success())),
        )
        .await
        .unwrap();
    app.approve_headless(&approval.token, "settlement fixture".into())
        .await
        .unwrap();
    assert_eq!(state(&app, &project).await, "succeeded");
    assert_eq!(app.headless.state.lock().unwrap().settle_faults, 0);
    app.close().await.unwrap();
}
