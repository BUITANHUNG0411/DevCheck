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
    drop(app);

    let app = App::open(root.path()).await.unwrap();
    let saved = app.engine().session(&session.id).unwrap();
    assert_eq!(saved.state, SessionState::Exited);
    assert_eq!(saved.exit_code, Some(12));
    assert_eq!(saved.name, "saved");
}
