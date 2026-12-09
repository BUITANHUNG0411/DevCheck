use super::*;

async fn create(app: &App, project: &str, name: &str, dependencies: &[&str]) -> String {
    app.save_headless_task(
        project,
        None,
        name,
        dependencies.iter().map(|id| (*id).into()).collect(),
    )
    .await
    .unwrap()
}

async fn prepare(app: &App, project: &str, task: &str, script: String) -> Result<Approval> {
    app.prepare_snapshot(
        project,
        AiProvider::Codex,
        Some(task.parse().unwrap()),
        fake(script),
    )
    .await
}

async fn approve(app: &App, project: &str, task: &str, script: String) {
    let approval = prepare(app, project, task, script).await.unwrap();
    assert_eq!(
        app.approve_headless(&approval.token, "synthetic scheduled prompt".into())
            .await
            .unwrap(),
        task
    );
}

async fn task(app: &App, project: &str, id: &str) -> Task {
    app.headless_tasks(project)
        .await
        .unwrap()
        .into_iter()
        .find(|task| task.id == id)
        .unwrap()
}

async fn wait_for_state(app: &App, project: &str, id: &str, expected: &str) {
    timeout(Duration::from_secs(8), async {
        loop {
            if task(app, project, id).await.state == expected {
                return;
            }
            sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("Task {id} did not become {expected}"));
}

fn hold() -> (String, String) {
    let marker = format!("scheduler-fixture-{}", uuid::Uuid::new_v4());
    let script = format!(
        "import subprocess, time; subprocess.Popen([{marker:?}, '60'], executable='/usr/bin/sleep', start_new_session=True); time.sleep(60)"
    );
    (script, marker)
}

fn successful_worker() -> String {
    format!("print({:?}, end='')", success())
}

#[tokio::test]
async fn scheduler_rejects_unknown_self_and_transitive_cycle_before_scheduling() {
    let TestApp {
        app, project, root, ..
    } = test_app().await;
    let first = create(&app, &project, "first", &[]).await;
    let second = create(&app, &project, "second", &[&first]).await;
    let third = create(&app, &project, "third", &[&second]).await;
    let other = root.path().join("other");
    fs::create_dir(&other).unwrap();
    let other = app
        .register_project(other.to_str().unwrap())
        .await
        .unwrap()
        .id;
    let foreign = create(&app, &other, "foreign", &[]).await;

    for (dependency, error) in [
        ("9999", "Unknown dependency"),
        (&foreign, "Unknown dependency"),
        (&first, "depend on itself"),
        (&third, "cannot form a cycle"),
    ] {
        assert!(
            app.save_headless_task(&project, Some(&first), "invalid", vec![dependency.into()])
                .await
                .unwrap_err()
                .to_string()
                .contains(error)
        );
    }
    let original = task(&app, &project, &first).await;
    assert_eq!(original.name, "first");
    assert!(original.dependencies.is_empty());
    assert!(app.headless_attempts(&project).await.unwrap().is_empty());
    app.close().await.unwrap();
}

#[tokio::test]
async fn scheduler_limits_workers_globally_and_dispatches_approved_tasks_in_fifo_order() {
    let TestApp {
        app, project, root, ..
    } = test_app().await;
    let repo = fixture_repo(root.path(), "second-project");
    let other = app
        .register_project(repo.to_str().unwrap())
        .await
        .unwrap()
        .id;
    let a = create(&app, &project, "a", &[]).await;
    let c = create(&app, &project, "c", &[]).await;
    let d = create(&app, &project, "d", &[]).await;
    let withdrawn = create(&app, &project, "withdrawn", &[]).await;
    let (script_a, marker_a) = hold();
    let (script_b, marker_b) = hold();
    let (script_c, marker_c) = hold();
    let (script_d, marker_d) = hold();
    approve(&app, &project, &a, script_a).await;
    // Standalone approvals use the same worker limit.
    let standalone = app
        .prepare_headless_with(&other, AiProvider::Codex, fake(script_b))
        .await
        .unwrap();
    let standalone_id = app
        .approve_headless(&standalone.token, "standalone fixture".into())
        .await
        .unwrap();
    let child_a = wait_for_process(marker_a.as_bytes()).await;
    let child_b = wait_for_process(marker_b.as_bytes()).await;

    let queued_run = app
        .prepare_headless_with(&other, AiProvider::Codex, fake(successful_worker()))
        .await
        .unwrap();
    let handle = timeout(
        Duration::from_secs(2),
        app.approve_headless(&queued_run.token, "queued standalone fixture".into()),
    )
    .await
    .expect("standalone approval must not wait for a worker")
    .unwrap();
    let queued_attempts = app.headless_attempts(&other).await.unwrap();
    assert!(
        queued_attempts
            .iter()
            .any(|run| run.id == handle && run.state == "queued")
    );
    app.cancel_headless(&handle).await.unwrap();
    let attempts = app.headless_attempts(&other).await.unwrap();
    assert_eq!(attempts.len(), 2);
    assert!(
        attempts
            .iter()
            .any(|run| run.id == handle && run.state == "cancelled")
    );
    assert!(attempts.iter().all(|run| run.state != "queued"));

    approve(&app, &project, &d, script_d).await;
    approve(&app, &project, &withdrawn, successful_worker()).await;
    approve(&app, &project, &c, script_c).await;
    app.cancel_headless_task(&project, &withdrawn)
        .await
        .unwrap();
    wait_for_state(&app, &project, &withdrawn, "cancelled").await;
    assert_eq!(app.headless_attempts(&project).await.unwrap().len(), 1);
    wait_for_state(&app, &project, &c, "queued").await;
    wait_for_state(&app, &project, &d, "queued").await;

    app.cancel_headless_task(&project, &a).await.unwrap();
    assert!(!child_a.exists());
    wait_for_process(marker_d.as_bytes()).await;
    assert!(child_b.exists());
    assert_eq!(app.headless_attempts(&project).await.unwrap().len(), 2);
    wait_for_state(&app, &project, &c, "queued").await;

    app.cancel_headless(&standalone_id).await.unwrap();
    assert!(!child_b.exists());
    wait_for_process(marker_c.as_bytes()).await;
    app.cancel_headless_task(&project, &d).await.unwrap();
    app.cancel_headless_task(&project, &c).await.unwrap();
    assert_eq!(app.headless_attempts(&project).await.unwrap().len(), 3);
    let attempts = app.headless_attempts(&other).await.unwrap();
    assert_eq!(attempts.len(), 2);
    assert!(
        attempts
            .iter()
            .any(|run| run.id == handle && run.state == "cancelled")
    );
    assert!(attempts.iter().all(|run| run.state != "queued"));
    app.close().await.unwrap();
}

#[tokio::test]
async fn scheduler_retries_only_after_fresh_approval_and_keeps_attempt_history() {
    let TestApp {
        app,
        project,
        root: _root,
        ..
    } = test_app().await;
    let id = create(&app, &project, "retry", &[]).await;
    approve(&app, &project, &id, "raise SystemExit(1)".into()).await;
    wait_for_state(&app, &project, &id, "failed").await;
    let approval = prepare(&app, &project, &id, successful_worker())
        .await
        .unwrap();
    let first = app.headless_attempts(&project).await.unwrap();
    assert_eq!(first.len(), 1);
    assert_ne!(first[0].state, "succeeded");
    app.approve_headless(&approval.token, "explicit retry fixture".into())
        .await
        .unwrap();
    wait_for_state(&app, &project, &id, "produced").await;
    let attempts = app.headless_attempts(&project).await.unwrap();
    assert_eq!(attempts.len(), 2);
    assert_eq!(attempts[0].state, "succeeded");
    assert_eq!(
        (&attempts[1].id, &attempts[1].state),
        (&first[0].id, &first[0].state)
    );
    assert!(
        attempts
            .iter()
            .all(|attempt| attempt.task_id.as_deref() == Some(id.as_str()))
    );
    app.close().await.unwrap();
}

#[tokio::test]
async fn scheduler_recovers_interrupted_tasks_and_durable_queue_without_replaying_attempts() {
    let TestApp {
        app, project, root, ..
    } = test_app().await;
    let interrupted = create(&app, &project, "in flight", &[]).await;
    let withdrawn = create(&app, &project, "withdrawn after restart", &[]).await;
    let last = create(&app, &project, "last", &[]).await;
    let first = create(&app, &project, "first", &[]).await;
    let second = create(&app, &project, "second", &[]).await;
    let project_id = project.parse().unwrap();
    let in_flight_id = interrupted.parse().unwrap();
    // Seed the claim boundary to simulate a crash after recording the attempt.
    app.store
        .queue_headless_task(in_flight_id, 0)
        .await
        .unwrap();
    let original = app
        .store
        .claim_headless(project_id, Some(in_flight_id), "codex", "base")
        .await
        .unwrap();
    assert!(
        app.store
            .claim_headless(project_id, Some(in_flight_id), "codex", "base")
            .await
            .is_err()
    );
    for id in [&withdrawn, &first, &second, &last] {
        app.store
            .queue_headless_task(id.parse().unwrap(), 0)
            .await
            .unwrap();
    }
    let stale = prepare(&app, &project, &first, successful_worker())
        .await
        .unwrap();
    app.close().await.unwrap();
    let app = App::open(&root.path().join("app")).await.unwrap();

    wait_for_state(&app, &project, &interrupted, "interrupted").await;
    let recovered: Vec<_> = app
        .headless_tasks(&project)
        .await
        .unwrap()
        .into_iter()
        .filter(|task| task.state == "approvalRequired")
        .map(|task| task.id)
        .collect();
    assert_eq!(
        recovered,
        [
            withdrawn.clone(),
            first.clone(),
            second.clone(),
            last.clone()
        ]
    );
    assert!(
        app.approve_headless(&stale.token, "stale".into())
            .await
            .is_err()
    );
    let attempts = app.headless_attempts(&project).await.unwrap();
    assert_eq!(attempts.len(), 1);
    assert_eq!(attempts[0].id, original.to_string());
    assert_eq!(attempts[0].state, "interrupted");
    approve(&app, &project, &last, successful_worker()).await;
    approve(&app, &project, &second, successful_worker()).await;
    assert_eq!(app.headless_attempts(&project).await.unwrap().len(), 1);
    let (script, marker) = hold();
    approve(&app, &project, &first, script).await;
    assert_eq!(app.headless_attempts(&project).await.unwrap().len(), 1);
    app.cancel_headless_task(&project, &withdrawn)
        .await
        .unwrap();
    wait_for_state(&app, &project, &withdrawn, "cancelled").await;
    wait_for_process(marker.as_bytes()).await;
    wait_for_state(&app, &project, &second, "produced").await;
    wait_for_state(&app, &project, &last, "produced").await;
    let attempts = app.headless_attempts(&project).await.unwrap();
    assert_eq!(attempts.len(), 4);
    assert_eq!(attempts[0].task_id.as_deref(), Some(last.as_str()));
    assert_eq!(attempts[1].task_id.as_deref(), Some(second.as_str()));
    assert_eq!(attempts[2].task_id.as_deref(), Some(first.as_str()));
    assert_eq!(attempts[3].id, original.to_string());
    app.cancel_headless_task(&project, &first).await.unwrap();
    app.close().await.unwrap();
}

#[tokio::test]
async fn scheduler_cancellation_reaps_worker_and_keeps_dependants_blocked() {
    let TestApp {
        app,
        project,
        root: _root,
        ..
    } = test_app().await;
    let id = create(&app, &project, "prerequisite", &[]).await;
    let dependant = create(&app, &project, "dependant", &[&id]).await;
    let (script, marker) = hold();
    approve(&app, &project, &id, script).await;
    let process = wait_for_process(marker.as_bytes()).await;
    app.cancel_headless_task(&project, &id).await.unwrap();
    assert!(!process.exists());
    wait_for_state(&app, &project, &id, "cancelled").await;
    assert!(
        prepare(&app, &project, &dependant, successful_worker())
            .await
            .is_err()
    );
    let attempts = app.headless_attempts(&project).await.unwrap();
    assert_eq!(attempts.len(), 1);
    assert_eq!(attempts[0].state, "cancelled");
    app.close().await.unwrap();
}

#[tokio::test]
async fn scheduler_dependant_requires_every_successful_attempt_to_be_applied() {
    let TestApp {
        app,
        project,
        root: _root,
        ..
    } = test_app().await;
    let first = create(&app, &project, "first", &[]).await;
    let second = create(&app, &project, "second", &[]).await;
    let dependant = create(&app, &project, "dependant", &[&first, &second]).await;
    for id in [&first, &second] {
        approve(&app, &project, id, successful_worker()).await;
        wait_for_state(&app, &project, id, "produced").await;
    }
    assert!(
        prepare(&app, &project, &dependant, successful_worker())
            .await
            .is_err()
    );
    let attempts = app.headless_attempts(&project).await.unwrap();
    assert!(app.mark_headless_applied("9999").await.is_err());
    app.mark_headless_applied(&attempts[0].id).await.unwrap();
    assert!(
        prepare(&app, &project, &dependant, successful_worker())
            .await
            .is_err()
    );
    app.mark_headless_applied(&attempts[1].id).await.unwrap();
    approve(&app, &project, &dependant, successful_worker()).await;
    wait_for_state(&app, &project, &dependant, "produced").await;
    app.close().await.unwrap();
}

#[tokio::test]
async fn scheduler_rejects_snapshot_approval_for_an_edited_or_cancelled_task() {
    let TestApp {
        app,
        project,
        root: _root,
        ..
    } = test_app().await;
    let id = create(&app, &project, "original", &[]).await;
    let approval = prepare(&app, &project, &id, successful_worker())
        .await
        .unwrap();
    app.save_headless_task(&project, Some(&id), "edited", vec![])
        .await
        .unwrap();
    assert!(
        app.approve_headless(&approval.token, "stale edit".into())
            .await
            .is_err()
    );
    let approval = prepare(&app, &project, &id, successful_worker())
        .await
        .unwrap();
    app.cancel_headless_task(&project, &id).await.unwrap();
    assert!(
        app.approve_headless(&approval.token, "stale cancellation".into())
            .await
            .is_err()
    );
    assert!(app.headless_attempts(&project).await.unwrap().is_empty());
    app.close().await.unwrap();
}

async fn execute_sql(root: &Path, sql: &str) {
    let output = tokio::process::Command::new("/usr/bin/python3")
        .args([
            "-c",
            "import sqlite3, sys\nwith sqlite3.connect(sys.argv[1]) as db:\n    db.executescript(sys.argv[2])",
        ])
        .arg(root.join("app/devdeck.sqlite"))
        .arg(sql)
        .output()
        .await
        .unwrap();
    assert!(output.status.success(), "{:?}", output);
}

#[tokio::test]
async fn scheduler_keeps_a_live_standalone_attempt_cancellable_after_history_rollover() {
    let TestApp {
        app,
        project,
        root: _root,
        ..
    } = test_app().await;
    let (script, marker) = hold();
    let approval = app
        .prepare_headless_with(&project, AiProvider::Codex, fake(script))
        .await
        .unwrap();
    let live = app
        .approve_headless(&approval.token, "long standalone run".into())
        .await
        .unwrap();
    let child = wait_for_process(marker.as_bytes()).await;

    // Populate the outcomes another worker could have settled during this run.
    let project_id = project.parse().unwrap();
    for _ in 0..51 {
        let id = app
            .store
            .start_headless(project_id, "codex", "newer-base")
            .await
            .unwrap();
        app.store.finish_headless(id, "succeeded").await.unwrap();
    }
    let attempts = app.headless_attempts(&project).await.unwrap();
    assert_eq!(attempts.len(), 51);
    assert_eq!(attempts.last().unwrap().id, live);
    assert_eq!(attempts.last().unwrap().state, "running");
    app.cancel_headless(&live).await.unwrap();
    assert!(!child.exists());
    assert_eq!(app.headless_attempts(&project).await.unwrap().len(), 50);
    app.close().await.unwrap();
}

#[tokio::test]
async fn scheduler_retries_a_failed_standalone_claim_when_both_workers_are_idle() {
    let TestApp {
        app, project, root, ..
    } = test_app().await;
    execute_sql(
        root.path(),
        "CREATE TRIGGER reject_claim BEFORE UPDATE OF state ON headless_attempts
         WHEN NEW.state = 'running' BEGIN
            UPDATE headless_attempts SET base = 'injected claim fault' WHERE id = OLD.id;
            SELECT RAISE(IGNORE);
         END;",
    )
    .await;
    let approval = app
        .prepare_headless_with(&project, AiProvider::Codex, fake(successful_worker()))
        .await
        .unwrap();
    let id = app
        .approve_headless(&approval.token, "retry fixture".into())
        .await
        .unwrap();
    timeout(Duration::from_secs(2), async {
        loop {
            let attempts = app.headless_attempts(&project).await.unwrap();
            if attempts[0].base == "injected claim fault" {
                assert_eq!(attempts[0].state, "queued");
                let _actions = app.headless.actions.lock().await;
                assert!(app.headless.state.lock().unwrap().running.is_empty());
                break;
            }
            sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .expect("the claim fault must be exercised");
    execute_sql(root.path(), "DROP TRIGGER reject_claim;").await;

    // No admission, cancellation or worker completion wakes the queue here.
    assert_eq!(state(&app, &project).await, "succeeded");
    let attempts = app.headless_attempts(&project).await.unwrap();
    assert_eq!(attempts.len(), 1);
    assert_eq!(attempts[0].id, id);
    app.close().await.unwrap();
}

#[tokio::test]
async fn standalone_approval_reports_locked_attempt_insert_and_preserves_snapshot_for_retry() {
    let TestApp {
        app, project, root, ..
    } = test_app().await;
    let approval = app
        .prepare_headless_with(&project, AiProvider::Codex, fake(successful_worker()))
        .await
        .unwrap();
    let mut lock = crate::tests::hold_write_lock(&root.path().join("app/devdeck.sqlite"));
    let result = app
        .approve_headless(&approval.token, "keep this prompt".into())
        .await;
    drop(lock.stdin.take());
    assert!(lock.wait().unwrap().success());
    let error = format!("{:#}", result.unwrap_err());
    assert!(error.contains("database is locked"), "{error}");
    assert!(app.headless_attempts(&project).await.unwrap().is_empty());
    let id = app
        .approve_headless(&approval.token, "keep this prompt".into())
        .await
        .unwrap();
    assert_eq!(state(&app, &project).await, "succeeded");
    let attempts = app.headless_attempts(&project).await.unwrap();
    assert_eq!(attempts.len(), 1);
    assert_eq!(attempts[0].id, id);
    app.close().await.unwrap();
}

#[tokio::test]
async fn failed_claim_keeps_fifo_position_through_reapproval_and_restart() {
    let TestApp {
        app, project, root, ..
    } = test_app().await;
    let tail = create(&app, &project, "tail", &[]).await;
    let head = create(&app, &project, "head", &[]).await;
    execute_sql(
        root.path(),
        "CREATE TRIGGER reject_claim BEFORE INSERT ON headless_attempts
        BEGIN SELECT RAISE(ABORT, 'injected claim failure'); END;",
    )
    .await;
    approve(&app, &project, &head, successful_worker()).await;
    wait_for_state(&app, &project, &head, "approvalRequired").await;
    approve(&app, &project, &tail, successful_worker()).await;
    approve(&app, &project, &head, successful_worker()).await;
    wait_for_state(&app, &project, &head, "approvalRequired").await;
    assert_eq!(task(&app, &project, &tail).await.state, "queued");
    assert!(app.headless_attempts(&project).await.unwrap().is_empty());

    execute_sql(root.path(), "DROP TRIGGER reject_claim;").await;
    app.close().await.unwrap();
    let app = App::open(&root.path().join("app")).await.unwrap();
    approve(&app, &project, &tail, successful_worker()).await;
    assert_eq!(task(&app, &project, &tail).await.state, "queued");
    assert!(app.headless_attempts(&project).await.unwrap().is_empty());
    approve(&app, &project, &head, successful_worker()).await;
    wait_for_state(&app, &project, &head, "produced").await;
    wait_for_state(&app, &project, &tail, "produced").await;
    let ids: Vec<_> = app
        .headless_attempts(&project)
        .await
        .unwrap()
        .into_iter()
        .map(|attempt| attempt.task_id.unwrap())
        .collect();
    assert_eq!(ids, [tail, head]);
    app.close().await.unwrap();
}

#[tokio::test]
async fn failed_cancellation_keeps_pending_and_queued_task_approvals() {
    let TestApp {
        app, project, root, ..
    } = test_app().await;
    let head = create(&app, &project, "head", &[]).await;
    let tail = create(&app, &project, "tail", &[]).await;
    app.store
        .queue_headless_task(head.parse().unwrap(), 0)
        .await
        .unwrap();
    app.close().await.unwrap();
    let app = App::open(&root.path().join("app")).await.unwrap();
    let approval = prepare(&app, &project, &tail, successful_worker())
        .await
        .unwrap();
    execute_sql(root.path(), "CREATE TRIGGER reject_cancel BEFORE UPDATE ON headless_tasks
        WHEN NEW.state = 'cancelled' BEGIN SELECT RAISE(ABORT, 'injected cancellation failure'); END;").await;
    assert!(app.cancel_headless_task(&project, &tail).await.is_err());
    app.approve_headless(&approval.token, "still approved".into())
        .await
        .unwrap();
    assert!(app.cancel_headless_task(&project, &tail).await.is_err());
    assert_eq!(task(&app, &project, &tail).await.state, "queued");
    execute_sql(root.path(), "DROP TRIGGER reject_cancel;").await;
    app.cancel_headless_task(&project, &head).await.unwrap();
    wait_for_state(&app, &project, &tail, "produced").await;
    app.close().await.unwrap();
}

#[tokio::test]
async fn scheduler_snapshot_discard_never_reports_success_for_scheduled_task_handles() {
    let TestApp {
        app,
        project,
        root: _root,
        ..
    } = test_app().await;
    let first = create(&app, &project, "running one", &[]).await;
    let second = create(&app, &project, "running two", &[]).await;
    let queued = create(&app, &project, "queued", &[]).await;
    let (one, one_marker) = hold();
    let (two, two_marker) = hold();
    approve(&app, &project, &first, one).await;
    approve(&app, &project, &second, two).await;
    let running = wait_for_process(one_marker.as_bytes()).await;
    wait_for_process(two_marker.as_bytes()).await;
    approve(&app, &project, &queued, successful_worker()).await;
    wait_for_state(&app, &project, &queued, "queued").await;
    // TASK-021 review: discarding a snapshot is idempotent only for snapshot tokens. The
    // numeric handle of a running or queued scheduled task must not report success.
    assert!(app.cancel_headless(&first).await.is_err());
    assert!(app.cancel_headless(&queued).await.is_err());
    assert!(running.exists());
    assert_eq!(task(&app, &project, &queued).await.state, "queued");
    app.cancel_headless_task(&project, &queued).await.unwrap();
    app.cancel_headless_task(&project, &first).await.unwrap();
    app.cancel_headless_task(&project, &second).await.unwrap();
    app.close().await.unwrap();
}
