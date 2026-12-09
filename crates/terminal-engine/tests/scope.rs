use devdeck_terminal::{Engine, Launch, ScopeManager, Session, SessionState};
use std::{path::PathBuf, process::Command};
use tokio::time::{Duration, sleep, timeout};

fn shell() -> Launch {
    Launch::shell(std::env::current_dir().unwrap(), "/bin/sh".into())
}

#[test]
fn cleanup_fixture_never_signals_a_numeric_pid() {
    // Cleanup must go through systemd's session scope, which owns the child handle.
    let source = include_str!("scope.rs");
    assert!(!source.lines().any(|line| {
        line.contains(concat!("Command::new(", "\"kill\")"))
            || line.contains(concat!(".arg(", "pid)"))
    }));
    let compact: String = source.chars().filter(|ch| !ch.is_whitespace()).collect();
    assert!(
        !compact.contains(concat!("libc::", "kill(")),
        "scope fixtures must signal through an owned handle or scope"
    );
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
        ctl: PathBuf::from("/nonexistent/systemctl"),
        ..ScopeManager::default()
    };
    let (engine, _) = Engine::with_scope_manager(vec![], manager);
    let session = engine.register("refused", shell()).unwrap();
    engine.start(&session.id).unwrap();
    timeout(Duration::from_secs(2), engine.wait_for_supervisors())
        .await
        .expect("failed launch leaked a supervisor");
    engine.join(&session.id).await.unwrap();
    assert!(!engine.has_active_supervisors());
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
        cwd: std::env::current_dir().unwrap(),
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
    assert!(
        !PathBuf::from(format!("/proc/{pid}")).exists(),
        "descendant survived"
    );
}

#[tokio::test]
async fn cgroup_handle_cleanup_issues_no_name_based_kill_or_stop() {
    use std::{fs, os::unix::fs::PermissionsExt};

    let dir = std::env::temp_dir().join(format!(
        "devdeck-ctl-probe-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&dir).unwrap();
    let wrapper = dir.join("systemctl-log");
    let log = dir.join("ctl.log");
    let real = ScopeManager::default().ctl;
    fs::write(
        &wrapper,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"{}\"\nexec \"{}\" \"$@\"\n",
            log.display(),
            real.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).unwrap();

    let manager = ScopeManager {
        ctl: wrapper,
        ..ScopeManager::default()
    };
    let (engine, _) = Engine::with_scope_manager(vec![], manager);
    let launch = Launch {
        executable: "/bin/sh".into(),
        args: vec![
            "-c".into(),
            "sleep 300 & echo $!; trap '' HUP; while :; do sleep 1; done".into(),
        ],
        cwd: std::env::current_dir().unwrap(),
        kind: devdeck_terminal::SessionKind::Shell,
        project_id: None,
        agent_id: None,
    };
    let session = engine.register("handle", launch).unwrap();
    engine.start(&session.id).unwrap();
    wait_running(&engine, &session.id).await;
    engine.stop(&session.id).await.unwrap();
    timeout(Duration::from_secs(8), engine.join(&session.id))
        .await
        .expect("handle join timed out")
        .unwrap();
    assert!(!scope_exists(&session.id));
    let output = engine.read(&session.id, 0).await.unwrap();
    let text = String::from_utf8_lossy(&output.bytes);
    let pid: i32 = text
        .lines()
        .find_map(|line| line.trim().parse().ok())
        .expect("descendant pid was not printed");
    sleep(Duration::from_millis(100)).await;
    assert!(
        !PathBuf::from(format!("/proc/{pid}")).exists(),
        "descendant survived"
    );

    let log_text = fs::read_to_string(&log).unwrap();
    assert!(
        log_text
            .lines()
            .any(|line| line.starts_with("--user show") || line.contains(" show ")),
        "identity probes did not go through the ctl wrapper:\n{log_text}"
    );
    assert!(
        !log_text
            .lines()
            .any(|line| line.contains(" kill ") || line.starts_with("--user kill")),
        "cleanup signaled the scope by unit name through the ctl wrapper:\n{log_text}"
    );
    assert!(
        !log_text
            .lines()
            .any(|line| line.contains(" stop ") || line.starts_with("--user stop")),
        "cleanup stopped the scope by unit name through the ctl wrapper:\n{log_text}"
    );

    fs::remove_dir_all(&dir).unwrap();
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

#[tokio::test]
async fn post_spawn_scope_failures_collect_the_direct_child() {
    use std::{fs, os::unix::fs::PermissionsExt};

    // A standalone manager fixture controls only command outcomes. The PTY
    // supervisor owns the real child handle in both cases.
    for activation_fails in [false, true] {
        let token = Session::new("fixture", shell()).id;
        let dir = std::env::temp_dir().join(format!("devdeck-scope-test-{token}"));
        fs::create_dir(&dir).unwrap();
        let run = dir.join("run");
        let ctl = dir.join("ctl");
        fs::write(&run, "#!/bin/sh\necho $$ > child\nshift 6\nexec \"$@\"\n").unwrap();
        let active = u8::from(activation_fails);
        fs::write(
            &ctl,
            format!(
                "#!/bin/sh\ncase \"$2\" in show) if [ {active} = 1 ]; then echo LoadState=not-found; exit 1; fi; printf 'ActiveState=active\\nInvocationID=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\\n';; kill) [ \"$5\" != SIGKILL ] || exit 1;; esac\nexit 0\n"
            ),
        )
        .unwrap();
        for script in [&run, &ctl] {
            fs::set_permissions(script, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let (engine, _updates) = Engine::with_scope_manager(vec![], ScopeManager { run, ctl });
        let mut launch = Launch::shell(dir.clone(), "/bin/sleep".into());
        // A finite fixture also exits on its own when run against the old supervisor.
        launch.args = vec!["8".into()];
        let session = engine.register("scope failure", launch).unwrap();
        engine.start(&session.id).unwrap();
        let pid = timeout(Duration::from_secs(2), async {
            loop {
                if let Ok(pid) = fs::read_to_string(dir.join("child"))
                    && let Ok(pid) = pid.trim().parse::<u32>()
                {
                    break pid;
                }
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        if !activation_fails {
            wait_running(&engine, &session.id).await;
            engine.request_shutdown();
        }
        timeout(Duration::from_secs(7), engine.join(&session.id))
            .await
            .unwrap()
            .unwrap();
        fs::remove_dir_all(&dir).unwrap();
        let expected = if activation_fails {
            SessionState::Failed
        } else {
            SessionState::Lost
        };
        assert_eq!(engine.session(&session.id).unwrap().state, expected);
        assert_eq!(engine.unreaped_scopes(), 0);
        assert!(
            !PathBuf::from(format!("/proc/{pid}")).exists(),
            "{expected:?} child survived or was not collected"
        );
    }
}
