use devdeck_persistence::Store;
use devdeck_terminal::{Launch, Session, SessionState};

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
