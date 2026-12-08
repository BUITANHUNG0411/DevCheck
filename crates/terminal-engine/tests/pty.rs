use devdeck_terminal::{Engine, Launch, SessionState};
use std::path::PathBuf;
use tokio::time::{Duration, timeout};

#[tokio::test]
async fn two_real_ptys_have_independent_input_and_geometry() {
    let (engine, _) = Engine::new(vec![]);
    let shell = Launch::shell(PathBuf::from("/tmp"), "/bin/sh".into());
    let first = engine.register("one", shell.clone()).unwrap();
    let second = engine.register("two", shell).unwrap();
    engine.start(&first.id).unwrap();
    engine.start(&second.id).unwrap();
    engine.resize(&first.id, 99, 37).await.unwrap();
    engine.resize(&second.id, 60, 21).await.unwrap();
    engine
        .input(
            &first.id,
            b"test -t 0 && test -t 1 && stty size; exit 7\n".to_vec(),
        )
        .await
        .unwrap();
    engine
        .input(
            &second.id,
            b"test -t 0 && test -t 1 && stty size; exit 0\n".to_vec(),
        )
        .await
        .unwrap();

    let first_output = finished_output(&engine, &first.id).await;
    let second_output = finished_output(&engine, &second.id).await;
    assert!(first_output.contains("37 99"));
    assert!(!first_output.contains("21 60"));
    assert!(second_output.contains("21 60"));
    assert_eq!(engine.session(&first.id).unwrap().exit_code, Some(7));
    assert_eq!(
        engine.session(&second.id).unwrap().state,
        SessionState::Exited
    );
}

#[tokio::test]
async fn closing_a_managed_shell_records_termination() {
    let (engine, _) = Engine::new(vec![]);
    let session = engine
        .register(
            "close",
            Launch::shell(PathBuf::from("/tmp"), "/bin/sh".into()),
        )
        .unwrap();
    engine.start(&session.id).unwrap();
    engine.stop(&session.id).await.unwrap();
    finished_output(&engine, &session.id).await;
    assert_eq!(
        engine.session(&session.id).unwrap().state,
        SessionState::Terminated
    );
    assert!(engine.input(&session.id, b"x".to_vec()).await.is_err());
}

async fn finished_output(engine: &Engine, id: &str) -> String {
    timeout(Duration::from_secs(8), async {
        let mut offset = 0;
        let mut output = Vec::new();
        loop {
            let chunk = engine.read(id, offset).await.unwrap();
            offset = chunk.offset + chunk.bytes.len() as u64;
            output.extend(chunk.bytes);
            if chunk.finished {
                return String::from_utf8_lossy(&output).into_owned();
            }
        }
    })
    .await
    .expect("session failed to exit")
}
