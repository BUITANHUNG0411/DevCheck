use crate::headless::sandbox::wait_natural_exit;
use std::process::Stdio;

/// The child checks, while still alive, whether its control pipe reached EOF.
/// Natural-exit waiting must keep the pipe open; EOF means cancellation to the bootstrap.
#[tokio::test]
async fn headless_natural_exit_wait_keeps_control_pipe_open() {
    let python = r#"
import os, select, sys, time
time.sleep(0.3)
readable, _, _ = select.select([0], [], [], 0)
sys.exit(125 if readable else 0)
"#;
    let mut child = tokio::process::Command::new("/usr/bin/python3")
        .args(["-I", "-c", python])
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let status = wait_natural_exit(&mut child).await.unwrap();
    assert_eq!(
        status.code(),
        Some(0),
        "control pipe closed during natural-exit wait"
    );
}
