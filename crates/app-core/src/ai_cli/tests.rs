use super::*;
use devdeck_persistence::Store;
use devdeck_terminal::{Engine, ScopeManager, SessionState};
use std::{
    fs::File,
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
    sync::Arc,
};
use tokio::time::{Duration, timeout};

impl SearchPath {
    fn fixture(directories: Vec<PathBuf>) -> Self {
        Self {
            directories,
            path_warning: None,
        }
    }
}

fn script(path: &Path, contents: &str) {
    fs::write(path, contents).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

#[test]
fn ai_cli_discovery_finds_path_and_user_installs_without_execution() {
    let root = tempfile::tempdir().unwrap();
    let bin = root.path().join("path bin");
    let home = root.path().join("home");
    let local = home.join(".local/bin");
    fs::create_dir(&bin).unwrap();
    fs::create_dir_all(&local).unwrap();
    let path = env::join_paths([Path::new(""), Path::new("relative"), &bin]).unwrap();
    let search = SearchPath::new(Some(path), Some(home));
    // Keep the test independent of any real installations on the runner.
    assert_eq!(search.directories[0], bin);
    assert_eq!(search.directories[1], local);
    assert_eq!(
        search.path_warning,
        Some("Relative PATH entries were ignored.")
    );
    let search = SearchPath::fixture(search.directories[..2].to_vec());
    let agy = local.join("agy");
    let codex = bin.join("codex");
    let marker = root.path().join("executed");
    let executable = root.path().join("symlink target");
    script(
        &executable,
        &format!("#!/bin/sh\ntouch '{}'\n", marker.display()),
    );
    symlink(&executable, &codex).unwrap();

    assert_eq!(
        search.find(AiProvider::Antigravity),
        Installation::Unavailable
    );
    fs::write(&agy, "").unwrap();
    assert_eq!(
        search.find(AiProvider::Antigravity),
        Installation::Incompatible
    );
    fs::remove_file(&agy).unwrap();
    symlink(&executable, &agy).unwrap();
    for provider in [AiProvider::Codex, AiProvider::Antigravity] {
        assert_eq!(
            search.find(provider),
            Installation::Available {
                executable: executable.canonicalize().unwrap()
            }
        );
    }
    assert!(!marker.exists(), "discovery executed the CLI");
}

#[test]
fn ai_cli_discovery_skips_denied_candidate_and_uses_later_path_entry() {
    let root = tempfile::tempdir().unwrap();
    let first = root.path().join("first");
    let later = root.path().join("later");
    fs::create_dir(&first).unwrap();
    fs::create_dir(&later).unwrap();
    let denied = first.join("codex");
    let expected = later.join("codex");
    script(&denied, "#!/bin/sh\nexit 10\n");
    // The owner cannot execute this even though an execute bit is set.
    // A privileged test runner can bypass the owner restriction.
    fs::set_permissions(&denied, fs::Permissions::from_mode(0o001)).unwrap();
    if has_effective_execute_access(&denied) {
        fs::set_permissions(&denied, fs::Permissions::from_mode(0o600)).unwrap();
    }
    script(&expected, "#!/bin/sh\nexit 20\n");

    assert_eq!(
        SearchPath::fixture(vec![first, later]).find(AiProvider::Codex),
        Installation::Available {
            executable: expected.canonicalize().unwrap(),
        },
    );
}

async fn read_through(app: &App, session: &Session, expected: &str, offset: &mut u64) -> String {
    timeout(Duration::from_secs(4), async {
        let mut output = Vec::new();
        loop {
            let chunk = app.engine().read(&session.id, *offset).await.unwrap();
            *offset = chunk.offset + chunk.bytes.len() as u64;
            output.extend(chunk.bytes);
            if chunk.finished
                || output
                    .windows(expected.len())
                    .any(|bytes| bytes == expected.as_bytes())
            {
                let output = String::from_utf8(output).unwrap();
                assert!(
                    output.contains(expected),
                    "{output:?}; session: {:?}",
                    app.engine().session(&session.id).unwrap()
                );
                return output;
            }
        }
    })
    .await
    .unwrap_or_else(|error| {
        panic!(
            "Expected native CLI output: {error}; session: {:?}",
            app.engine().session(&session.id).unwrap()
        )
    })
}

async fn fixture(
    root: &Path,
    project_path: &Path,
    ctl: PathBuf,
) -> (App, crate::projects::Project) {
    let run = root.join("run");
    script(
        &run,
        r#"#!/bin/sh
[ "$1" = "--expand-environment=no" ] || exit 125
[ "$9" = "--devdeck-ai-exec" ] || exit 125
shift 14
[ "$(dd bs=1 count=1 2>/dev/null | od -An -tu1 | tr -d ' ')" = 1 ] || exit 126
exec 0<&1
export DEVDECK_TASK_018_FIXTURE=synthetic-environment-value
exec "$@"
"#,
    );
    let (engine, changes) = Engine::with_scope_manager(vec![], ScopeManager { run, ctl });
    let database = root.join("devdeck.sqlite");
    let app = App::assemble(
        Store::open(&database).await.unwrap(),
        Arc::new(engine),
        changes,
        File::open(root).unwrap(),
    );
    let project = app
        .register_project(project_path.to_str().unwrap())
        .await
        .unwrap();
    (app, project)
}

#[tokio::test]
async fn ai_cli_pty_passes_native_auth_and_approval_through_without_persisting_io() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    let project_path = root.join("project with spaces");
    fs::create_dir(&project_path).unwrap();
    let bin = root.join("bin $HOME");
    fs::create_dir(&bin).unwrap();
    let (app, project) = fixture(&root, &project_path, crate::test_scope_control(&root)).await;
    let database = root.join("devdeck.sqlite");
    script(
        &bin.join("agy"),
        r#"#!/bin/sh
[ "$#" -eq 0 ] && [ -t 0 ] && [ -t 1 ] || exit 125
printf 'Authentication required: sign in with Antigravity\n'
exit 41
"#,
    );
    let auth = app
        .launch_ai_cli_from(
            &project.id,
            AiProvider::Antigravity,
            SearchPath::fixture(vec![bin.clone()]),
        )
        .await
        .unwrap();
    read_through(
        &app,
        &auth,
        "Authentication required: sign in with Antigravity",
        &mut 0,
    )
    .await;
    timeout(Duration::from_secs(4), app.engine().join(&auth.id))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(app.engine().session(&auth.id).unwrap().exit_code, Some(41));
    script(
        &bin.join("codex"),
        r#"#!/bin/sh
[ "$#" -eq 0 ] && [ -t 0 ] && [ -t 1 ] || exit 125
pwd -P
printf 'Native permission prompt: allow action?\n'
IFS= read -r answer || exit 42
printf 'Answered <%s>; fixture env <%s>\n' "$answer" "$DEVDECK_TASK_018_FIXTURE"
"#,
    );
    let session = app
        .launch_ai_cli_from(
            &project.id,
            AiProvider::Codex,
            SearchPath::fixture(vec![bin.clone()]),
        )
        .await
        .unwrap();
    assert!(matches!(session.launch.kind, SessionKind::InteractiveAi));
    assert_eq!(
        session.launch.project_id.as_deref(),
        Some(project.id.as_str())
    );
    assert_eq!(session.launch.executable, bin.join("codex"));
    assert!(session.launch.args.is_empty());
    assert_eq!(session.launch.cwd, project_path);
    let mut offset = 0;
    let initial = read_through(
        &app,
        &session,
        "Native permission prompt: allow action?",
        &mut offset,
    )
    .await;
    assert!(initial.contains(project_path.to_str().unwrap()));
    assert!(!initial.contains("Answered"));
    assert!(
        timeout(Duration::from_millis(200), async {
            loop {
                let chunk = app.engine().read(&session.id, offset).await.unwrap();
                offset = chunk.offset + chunk.bytes.len() as u64;
                if chunk.finished
                    || chunk
                        .bytes
                        .windows(b"Answered".len())
                        .any(|bytes| bytes == b"Answered")
                {
                    break;
                }
            }
        })
        .await
        .is_err(),
        "The CLI received input before the user answered"
    );
    assert_eq!(
        app.engine().session(&session.id).unwrap().state,
        SessionState::Running
    );
    app.engine()
        .input(&session.id, b"deny-synthetic-action\n".to_vec())
        .await
        .unwrap();
    read_through(
        &app,
        &session,
        "Answered <deny-synthetic-action>; fixture env <synthetic-environment-value>",
        &mut offset,
    )
    .await;
    timeout(Duration::from_secs(4), app.engine().join(&session.id))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        app.engine().session(&session.id).unwrap().exit_code,
        Some(0)
    );
    assert!(app.launch(&session.name, session.launch).await.is_err());

    fs::rename(&project_path, root.join("previous")).unwrap();
    symlink(root.join("previous"), &project_path).unwrap();
    let error = app
        .launch_ai_cli_from(
            &project.id,
            AiProvider::Codex,
            SearchPath::fixture(vec![bin]),
        )
        .await
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("Project directory is unavailable")
    );
    app.shutdown().await.unwrap();
    app.close().await.unwrap();

    let reopened = Store::open(&database).await.unwrap();
    assert_eq!(reopened.history_page(None).await.unwrap().len(), 2);
    drop(reopened);
    for path in [&database, &root.join("devdeck.sqlite-wal")] {
        if path == &database || path.exists() {
            let contents = fs::read(path).unwrap();
            for marker in [
                "Authentication required",
                "Native permission prompt",
                "deny-synthetic-action",
                "Answered",
                "DEVDECK_TASK_018_FIXTURE",
                "synthetic-environment-value",
            ] {
                assert!(
                    !contents
                        .windows(marker.len())
                        .any(|bytes| bytes == marker.as_bytes())
                );
            }
        }
    }
}

#[tokio::test]
async fn ai_cli_stop_and_shutdown_collect_the_child_and_stop_its_scope() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().canonicalize().unwrap();
    let ctl = root.join("ctl");
    script(
        &ctl,
        r#"#!/bin/sh
case "$2" in
    show) printf 'ActiveState=active\nInvocationID=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n';;
    kill|stop) printf '%s\n' "$*" >> "${0}.operations";;
esac
"#,
    );
    script(
        &root.join("codex"),
        r#"#!/bin/sh
trap '' HUP
printf 'Awaiting permission\n'
read -r reply
"#,
    );
    let (app, project) = fixture(&root, &root, ctl).await;
    for close_app in [false, true] {
        let session = app
            .launch_ai_cli_from(
                &project.id,
                AiProvider::Codex,
                SearchPath::fixture(vec![root.clone()]),
            )
            .await
            .unwrap();
        read_through(&app, &session, "Awaiting permission", &mut 0).await;
        let engine = app.engine();
        let pid = engine.session(&session.id).unwrap().pid.unwrap();
        timeout(Duration::from_secs(5), async {
            if close_app {
                app.shutdown().await.unwrap();
            } else {
                engine.stop(&session.id).await.unwrap();
                engine.join(&session.id).await.unwrap();
            }
        })
        .await
        .unwrap();
        assert_eq!(
            engine.session(&session.id).unwrap().state,
            SessionState::Terminated
        );
        assert_eq!(engine.unreaped_scopes(), 0);
        assert!(!Path::new(&format!("/proc/{pid}")).exists());
        let unit = format!("devdeck-{}.scope", session.id);
        let operations = fs::read_to_string(root.join("ctl.operations")).unwrap();
        assert!(operations.contains(&format!(
            "--user kill --kill-whom=all --signal SIGKILL {unit}\n"
        )));
        assert!(operations.contains(&format!("--user stop {unit}\n")));
    }
    app.close().await.unwrap();
}

#[tokio::test]
async fn ai_cli_app_close_waits_for_sigkill_scope_cleanup_past_three_seconds() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().canonicalize().unwrap();
    let ctl = root.join("ctl");
    script(
        &ctl,
        r#"#!/usr/bin/python3
from pathlib import Path
import sys
import time

root = Path(__file__).parent
command = sys.argv[2]
signal = sys.argv[5] if command == "kill" else None
if command == "show":
    print("ActiveState=active\nInvocationID=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
elif signal == "SIGHUP":
    (root / "hup").write_text(str(time.monotonic()))
elif signal == "SIGKILL":
    if time.monotonic() - float((root / "hup").read_text()) < 3.2:
        sys.exit(1)
    (root / "kill").touch()
elif command == "stop":
    # Stop can report success while the owned scope still reports active.
    # Only the accepted SIGKILL above proves escalation reached this fixture.
    (root / "stop").touch()
"#,
    );
    script(
        &root.join("codex"),
        "#!/bin/sh\ntrap '' HUP\nprintf 'Awaiting permission\\n'\nread -r reply\n",
    );
    let (app, project) = fixture(&root, &root, ctl).await;
    let session = app
        .launch_ai_cli_from(
            &project.id,
            AiProvider::Codex,
            SearchPath::fixture(vec![root.clone()]),
        )
        .await
        .unwrap();
    read_through(&app, &session, "Awaiting permission", &mut 0).await;
    let pid = app.engine().session(&session.id).unwrap().pid.unwrap();

    // Native window close performs bounded shutdown before releasing persistence.
    let shutdown = app.shutdown().await;
    app.close().await.unwrap();
    shutdown.unwrap();
    assert!(root.join("kill").exists());
    assert!(root.join("stop").exists());
    assert!(!Path::new(&format!("/proc/{pid}")).exists());
}

#[tokio::test]
async fn ai_cli_app_close_retries_owned_scope_after_manager_recovers() {
    // Reap the fixture's orphaned descendant in an isolated process, even when
    // the runner's PID 1 does not reap children.
    const SUBREAPER: &str = "DEVDECK_TEST_AI_SUBREAPER";
    if env::var_os(SUBREAPER).is_none() {
        let status = std::process::Command::new("/usr/bin/python3")
            .args([
                "-c",
                r#"
import ctypes
import os
import subprocess
import sys

assert ctypes.CDLL(None).prctl(36, 1, 0, 0, 0) == 0  # PR_SET_CHILD_SUBREAPER
result = subprocess.call(sys.argv[1:])
try:
    while True:
        os.wait()
except ChildProcessError:
    pass
sys.exit(result)
"#,
            ])
            .arg(env::current_exe().unwrap())
            .args([
                "--exact",
                "ai_cli::tests::ai_cli_app_close_retries_owned_scope_after_manager_recovers",
            ])
            .env(SUBREAPER, "1")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().canonicalize().unwrap();
    let ctl = root.join("ctl");
    script(
        &ctl,
        r#"#!/bin/sh
case "$2" in
    show)
        printf 'ActiveState=active\nInvocationID=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n'
        [ ! -e "$0.ready" ] || : > "$0.rechecked"
        ;;
    kill|stop)
        [ -e "$0.ready" ] && [ -e "$0.rechecked" ] || exit 1
        if [ "$2" = stop ]; then
            : > "$0.release"
            while [ ! -e "$0.descendant-exited" ]; do sleep .01; done
        fi
        ;;
esac
"#,
    );
    script(
        &root.join("codex"),
        r#"#!/usr/bin/python3
from pathlib import Path
import os
import signal
import time

signal.signal(signal.SIGHUP, signal.SIG_IGN)
if os.fork() == 0:
    os.setsid()
    Path("descendant-ready").touch()
    until = time.monotonic() + 8
    while not Path("ctl.release").exists() and time.monotonic() < until:
        time.sleep(.01)
    Path("ctl.descendant-exited").touch()
    os._exit(0)
until = time.monotonic() + 2
while not Path("descendant-ready").exists() and time.monotonic() < until:
    time.sleep(.01)
assert Path("descendant-ready").exists()
"#,
    );
    let (app, project) = fixture(&root, &root, ctl).await;
    let session = app
        .launch_ai_cli_from(
            &project.id,
            AiProvider::Codex,
            SearchPath::fixture(vec![root.clone()]),
        )
        .await
        .unwrap();
    timeout(Duration::from_secs(3), app.engine().join(&session.id))
        .await
        .unwrap()
        .unwrap();
    let ended = app.engine().session(&session.id).unwrap();
    assert_eq!(ended.exit_code, Some(0));
    assert!(ended.scope_cleanup_pending);
    assert!(!root.join("ctl.descendant-exited").exists());

    fs::write(root.join("ctl.ready"), "").unwrap();
    let shutdown = app.shutdown().await;
    let cleaned = root.join("ctl.descendant-exited").exists();
    let pending = app
        .engine()
        .session(&session.id)
        .unwrap()
        .scope_cleanup_pending;
    // Release the fixture even on failure.
    fs::write(root.join("ctl.release"), "").unwrap();
    timeout(Duration::from_secs(2), async {
        while !root.join("ctl.descendant-exited").exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    app.close().await.unwrap();

    shutdown.unwrap();
    assert!(cleaned, "the descendant survived shutdown");
    assert!(!pending);
}

#[test]
fn ai_cli_discovery_offers_only_codex_in_v1() {
    // Antigravity is not in v1 (BL-070). Its search and launch code remains, but
    // discovery and the UI must not offer it.
    assert!(matches!(super::DISCOVERED_PROVIDERS, [AiProvider::Codex]));
}
