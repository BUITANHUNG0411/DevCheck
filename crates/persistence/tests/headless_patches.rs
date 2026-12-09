use devdeck_persistence::Store;

const DIGEST: &str = "0123456789abcdef0123456789abcdef01234567";

#[tokio::test]
async fn headless_patch_state_moves_only_through_reviewed_apply() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(&root.path().join("patches.sqlite"))
        .await
        .unwrap();
    store.register_project("/fixture").await.unwrap();
    let task = store
        .save_headless_task(1, None, "build", &[])
        .await
        .unwrap();
    store.queue_headless_task(task, 0).await.unwrap();
    let attempt = store
        .claim_headless(1, Some(task), "codex", "base")
        .await
        .unwrap();
    store.finish_headless(attempt, "succeeded").await.unwrap();

    // Only a succeeded attempt can carry a patch, and the base must match.
    assert!(
        store
            .record_headless_patch(attempt, "other", DIGEST, "patch", None)
            .await
            .is_err()
    );
    store
        .record_headless_patch(attempt, "base", DIGEST, "patch", None)
        .await
        .unwrap();
    let recorded = store.headless_patch(1, attempt).await.unwrap().unwrap();
    assert_eq!(
        (recorded.state.as_str(), recorded.task_id),
        ("ready", Some(task))
    );
    assert!(store.headless_patch(2, attempt).await.unwrap().is_none());

    // Apply requires the approved digest and cannot run twice.
    assert!(
        store
            .begin_headless_patch_apply(attempt, "wrong")
            .await
            .is_err()
    );
    store
        .begin_headless_patch_apply(attempt, DIGEST)
        .await
        .unwrap();
    assert!(
        store
            .begin_headless_patch_apply(attempt, DIGEST)
            .await
            .is_err()
    );
    store
        .abort_headless_patch_apply(attempt, "conflict")
        .await
        .unwrap();
    let retained = store.headless_patch(1, attempt).await.unwrap().unwrap();
    assert_eq!(
        (retained.state.as_str(), retained.reason.as_str()),
        ("ready", "conflict")
    );

    store
        .begin_headless_patch_apply(attempt, DIGEST)
        .await
        .unwrap();
    store.complete_headless_patch_apply(attempt).await.unwrap();
    let applied = store.headless_patch(1, attempt).await.unwrap().unwrap();
    assert_eq!(applied.state, "applied");
    let tasks = store.headless_tasks(1).await.unwrap();
    assert_eq!(tasks[0].state, "applied");
}

#[tokio::test]
async fn headless_patch_rejections_are_stored_without_a_body_and_interrupted_applies_recover() {
    let root = tempfile::tempdir().unwrap();
    let db = root.path().join("rejected.sqlite");
    let store = Store::open(&db).await.unwrap();
    store.register_project("/fixture").await.unwrap();
    let attempt = store.start_headless(1, "codex", "base").await.unwrap();
    store.finish_headless(attempt, "succeeded").await.unwrap();
    store
        .record_headless_patch(
            attempt,
            "base",
            "",
            "ignored",
            Some("Deleting files is not supported in v1"),
        )
        .await
        .unwrap();
    let rejected = store.headless_patch(1, attempt).await.unwrap().unwrap();
    assert_eq!(
        (rejected.state.as_str(), rejected.patch.as_str()),
        ("rejected", "")
    );
    assert!(rejected.reason.contains("Deleting files"));
    assert!(store.begin_headless_patch_apply(attempt, "").await.is_err());

    let second = store.start_headless(1, "codex", "base").await.unwrap();
    store.finish_headless(second, "succeeded").await.unwrap();
    store
        .record_headless_patch(second, "base", DIGEST, "patch", None)
        .await
        .unwrap();
    store
        .begin_headless_patch_apply(second, DIGEST)
        .await
        .unwrap();
    drop(store);
    let reopened = Store::open(&db).await.unwrap();
    reopened.recover_headless().await.unwrap();
    let interrupted = reopened.headless_patch(1, second).await.unwrap().unwrap();
    assert_eq!(interrupted.state, "interrupted");
    assert!(
        reopened
            .begin_headless_patch_apply(second, DIGEST)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn headless_patch_interrupted_when_restore_cannot_be_verified() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(&root.path().join("interrupt.sqlite"))
        .await
        .unwrap();
    store.register_project("/fixture").await.unwrap();
    let attempt = store.start_headless(1, "codex", "base").await.unwrap();
    store.finish_headless(attempt, "succeeded").await.unwrap();
    store
        .record_headless_patch(attempt, "base", DIGEST, "patch", None)
        .await
        .unwrap();
    store
        .begin_headless_patch_apply(attempt, DIGEST)
        .await
        .unwrap();
    store
        .interrupt_headless_patch_apply(attempt, "restore could not be verified")
        .await
        .unwrap();
    let interrupted = store.headless_patch(1, attempt).await.unwrap().unwrap();
    assert_eq!(
        (interrupted.state.as_str(), interrupted.reason.as_str()),
        ("interrupted", "restore could not be verified")
    );
    // An interrupted patch is never applicable again without a new review.
    assert!(
        store
            .begin_headless_patch_apply(attempt, DIGEST)
            .await
            .is_err()
    );
    assert!(
        store
            .interrupt_headless_patch_apply(attempt, "again")
            .await
            .is_err()
    );
}
