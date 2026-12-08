use devdeck_terminal::{Engine, Launch, ScopeManager, SessionState};
use std::{path::PathBuf, process::Command};
use tokio::time::{Duration, sleep, timeout};

fn shell() -> Launch {
    Launch::shell(PathBuf::from("/tmp"), "/bin/sh".into())
}

fn scope_exists(id: &str) -> bool {
    let unit = format!("devdeck-{id}.scope");
    Command::new("systemctl")
        .args(["--user", "is-active", "--quiet", &unit])
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

#[tokio::test]
async fn unavailable_user_manager_refuses_before_launch() {
    let manager = ScopeManager {
        run: "systemd-run".into(),
        ctl: PathBuf::from("/nonexistent/systemctl"),
    };
    let (engine, _) = Engine::with_scope_manager(vec![], manager);
    let session = engine.register("refused", shell()).unwrap();
    engine.start(&session.id).unwrap();
    engine.join(&session.id).await.unwrap();
    let session = engine.session(&session.id).unwrap();
    assert_eq!(session.state, SessionState::Failed);
    assert!(session.pid.is_none());
    assert!(
        session
            .error
            .unwrap()
            .contains("refusing to launch uncontained")
    );
}

#[tokio::test]
async fn regular_stop_reaps_scope_and_joins() {
    let (engine, _) = Engine::new(vec![]);
    let session = engine.register("regular", shell()).unwrap();
    engine.start(&session.id).unwrap();
    wait_running(&engine, &session.id).await;
    assert!(scope_exists(&session.id));
    engine.stop(&session.id).await.unwrap();
    timeout(Duration::from_secs(8), engine.join(&session.id))
        .await
        .expect("join timed out")
        .unwrap();
    assert_eq!(
        engine.session(&session.id).unwrap().state,
        SessionState::Terminated
    );
    assert!(!scope_exists(&session.id));
}

#[tokio::test]
async fn forced_stop_kills_descendants_in_scope() {
    let (engine, _) = Engine::new(vec![]);
    let launch = Launch {
        executable: "/bin/sh".into(),
        args: vec![
            "-c".into(),
            "sleep 300 & echo $!; trap '' HUP; while :; do sleep 1; done".into(),
        ],
        cwd: PathBuf::from("/tmp"),
        kind: devdeck_terminal::SessionKind::Shell,
        project_id: None,
        agent_id: None,
    };
    let session = engine.register("forced", launch).unwrap();
    engine.start(&session.id).unwrap();
    wait_running(&engine, &session.id).await;
    engine.stop(&session.id).await.unwrap();
    timeout(Duration::from_secs(8), engine.join(&session.id))
        .await
        .expect("forced join timed out")
        .unwrap();
    assert!(!scope_exists(&session.id));
    let output = engine.read(&session.id, 0).await.unwrap();
    let text = String::from_utf8_lossy(&output.bytes);
    let pid: i32 = text
        .lines()
        .find_map(|line| line.trim().parse().ok())
        .expect("descendant pid was not printed");
    sleep(Duration::from_millis(100)).await;
    assert_ne!(unsafe { libc::kill(pid, 0) }, 0, "descendant survived");
}

#[tokio::test]
async fn foreground_job_control_is_routed_to_the_scope() {
    let (engine, _) = Engine::new(vec![]);
    let session = engine.register("job", shell()).unwrap();
    engine.start(&session.id).unwrap();
    wait_running(&engine, &session.id).await;
    engine
        .input(&session.id, b"sleep 300\n".to_vec())
        .await
        .unwrap();
    sleep(Duration::from_millis(300)).await;
    engine.stop(&session.id).await.unwrap();
    timeout(Duration::from_secs(8), engine.join(&session.id))
        .await
        .expect("foreground join timed out")
        .unwrap();
    assert!(!scope_exists(&session.id));
    assert_eq!(
        engine.session(&session.id).unwrap().state,
        SessionState::Terminated
    );
}

async fn wait_running(engine: &Engine, id: &str) {
    timeout(Duration::from_secs(5), async {
        while engine.session(id).unwrap().state != SessionState::Running {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("session did not start");
}
