use super::{App, profiles::RunProfile};
use devdeck_persistence::Store;
use devdeck_terminal::{Engine, ScopeManager, SessionState};
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
    sync::Arc,
};
use tokio::time::{Duration, timeout};

fn script(path: &Path, source: &str) {
    fs::write(path, source).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

async fn fixture(root: &Path, active: bool) -> (App, String) {
    let run = root.join("run");
    script(
        &run,
        r#"#!/usr/bin/python3
import os
import sys

args = sys.argv[1:]
assert args[0] == "--expand-environment=no"
assert all("synthetic value" not in arg for arg in args)
assert "DEVDECK_TASK_015_TEST_VALUE" not in os.environ
launcher, mode, prefix, count, cwd, device, inode, *argv = args[args.index("--") + 1:]
assert launcher == f"/proc/{os.getppid()}/exe"
assert mode == "--devdeck-run-exec"
assert os.getcwd() == cwd
directory = os.stat(cwd)
assert (directory.st_dev, directory.st_ino) == (int(device), int(inode))
for index in range(int(count)):
    key, value = os.environ.pop(f"{prefix}{index}").split("=", 1)
    os.environ[key] = value
try:
    os.execve(argv[0], argv, os.environ)
except OSError as error:
    sys.exit(str(error))
"#,
    );
    let ctl = root.join("ctl");
    script(
        &ctl,
        if active {
            "#!/bin/sh\ncase \"$2\" in show) printf 'ActiveState=active\\nInvocationID=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\\n';; esac\n"
        } else {
            "#!/bin/sh\ncase \"$2\" in show) echo LoadState=not-found; exit 1;; esac\n"
        },
    );
    let (engine, changes) = Engine::with_scope_manager(vec![], ScopeManager { run, ctl });
    let store = Store::open(&root.join("devdeck.sqlite")).await.unwrap();
    let app = App::assemble(
        store,
        Arc::new(engine),
        changes,
        fs::File::open(root).unwrap(),
    );
    let project = root.join("project");
    fs::create_dir(&project).unwrap();
    let id = app
        .register_project(project.to_str().unwrap())
        .await
        .unwrap()
        .id;
    (app, id)
}

fn profile(executable: &Path, args: &[&str], directory: &str) -> RunProfile {
    RunProfile {
        name: "Build".into(),
        executable: executable.to_str().unwrap().into(),
        args: args.iter().map(|arg| (*arg).into()).collect(),
        directory: directory.into(),
    }
}

async fn output(app: &App, id: &str, mut offset: u64) -> (u64, Vec<u8>) {
    let mut bytes = Vec::new();
    let mut first = None;
    loop {
        let chunk = timeout(Duration::from_secs(4), app.engine().read(id, offset))
            .await
            .unwrap()
            .unwrap();
        first.get_or_insert(chunk.offset);
        offset = chunk.offset + chunk.bytes.len() as u64;
        bytes.extend(chunk.bytes);
        if chunk.finished {
            return (first.unwrap(), bytes);
        }
    }
}

#[tokio::test]
async fn saved_profile_keeps_literal_arguments_and_reports_short_lived_nonzero_exit() {
    let root = tempfile::tempdir().unwrap();
    let (app, project) = fixture(root.path(), false).await;
    let executable = root.path().join("build= ü");
    script(&executable, "#!/bin/sh\nprintf '<%s>\\n' \"$@\"\nexit 27\n");
    let args = ["with space", "\"literal\"", "", "สวัสดี", "${HOME} $HOME"];
    let saved = profile(&executable, &args, "");
    app.save_run_profile(&project, saved.clone()).await.unwrap();
    assert_eq!(app.run_profiles(&project).await.unwrap(), [saved]);
    let run = app
        .run_profile(&project, "Build", Default::default())
        .await
        .unwrap();
    let (_, bytes) = output(&app, &run.id, 0).await;
    assert_eq!(
        String::from_utf8(bytes).unwrap(),
        args.iter()
            .map(|arg| format!("<{arg}>\r\n"))
            .collect::<String>()
    );
    assert_eq!(app.engine().session(&run.id).unwrap().exit_code, Some(27));

    let missing = root.path().join("missing");
    app.save_run_profile(&project, profile(&missing, &[], ""))
        .await
        .unwrap();
    let failed = app
        .run_profile(&project, "Build", Default::default())
        .await
        .unwrap();
    let (_, bytes) = output(&app, &failed.id, 0).await;
    let failed = app.engine().session(&failed.id).unwrap();
    assert!(failed.error.is_some() || failed.exit_code.is_some_and(|code| code != 0));
    assert!(failed.error.is_some() || String::from_utf8_lossy(&bytes).contains("missing"));
    app.shutdown().await.unwrap();
    app.close().await.unwrap();
}

#[tokio::test]
async fn profile_revalidates_root_and_rejects_working_directory_escapes() {
    let root = tempfile::tempdir().unwrap();
    let (app, project) = fixture(root.path(), true).await;
    let work = root.path().join("project/work");
    fs::create_dir(&work).unwrap();
    symlink(root.path(), root.path().join("project/link")).unwrap();
    assert!(
        app.save_run_profile(&project, profile(Path::new("/bin/pwd"), &[], "../"))
            .await
            .is_err()
    );
    assert!(
        app.save_run_profile(&project, profile(Path::new("/bin/pwd"), &[], "/"))
            .await
            .is_err()
    );
    app.save_run_profile(&project, profile(Path::new("/bin/pwd"), &[], "link"))
        .await
        .unwrap();
    assert!(
        app.run_profile(&project, "Build", Default::default())
            .await
            .is_err()
    );
    app.save_run_profile(&project, profile(Path::new("/bin/pwd"), &[], "work"))
        .await
        .unwrap();
    let run = app
        .run_profile(&project, "Build", Default::default())
        .await
        .unwrap();
    assert_eq!(
        output(&app, &run.id, 0).await.1,
        format!("{}\r\n", work.display()).as_bytes()
    );
    fs::rename(&work, root.path().join("outside")).unwrap();
    symlink(root.path().join("outside"), &work).unwrap();
    assert!(
        app.run_profile(&project, "Build", Default::default())
            .await
            .is_err()
    );
    fs::rename(root.path().join("project"), root.path().join("previous")).unwrap();
    symlink(root.path().join("previous"), root.path().join("project")).unwrap();
    assert!(
        app.run_profile(&project, "Build", Default::default())
            .await
            .is_err()
    );
    app.shutdown().await.unwrap();
    app.close().await.unwrap();
}

#[tokio::test]
async fn profile_overrides_are_per_run_and_output_is_live_bounded_and_never_persisted() {
    let root = tempfile::tempdir().unwrap();
    let (app, project) = fixture(root.path(), true).await;
    let executable = root.path().join("build= ü");
    let key = "DEVDECK_TASK_015_TEST_VALUE";
    let value = "synthetic value; \"quoted\" $HOME";
    script(
        &executable,
        r#"#!/bin/sh
printf 'live-marker:<%s>\n' "${DEVDECK_TASK_015_TEST_VALUE-unset}"
if [ -n "${DEVDECK_TASK_015_TEST_VALUE+x}" ]; then
    while [ ! -f release ]; do sleep .01; done
    head -c 600000 /dev/zero | tr '\000' x
    printf 'tail-marker\n'
fi
"#,
    );
    app.save_run_profile(&project, profile(&executable, &[], ""))
        .await
        .unwrap();
    let run = app
        .run_profile(&project, "Build", [(key.into(), value.into())].into())
        .await
        .unwrap();
    let expected = format!("live-marker:<{value}>\r\n");
    let mut initial = Vec::new();
    timeout(Duration::from_secs(4), async {
        while initial.len() < expected.len() {
            let chunk = app
                .engine()
                .read(&run.id, initial.len() as u64)
                .await
                .unwrap();
            assert!(!chunk.finished);
            initial.extend(chunk.bytes);
        }
    })
    .await
    .unwrap();
    assert_eq!(initial, expected.as_bytes());
    let other = app
        .run_profile(&project, "Build", Default::default())
        .await
        .unwrap();
    assert_eq!(
        output(&app, &other.id, 0).await.1,
        b"live-marker:<unset>\r\n"
    );
    assert!(std::env::var_os(key).is_none());

    fs::write(root.path().join("project/release"), "").unwrap();
    timeout(Duration::from_secs(4), app.engine().join(&run.id))
        .await
        .unwrap()
        .unwrap();
    let (offset, tail) = output(&app, &run.id, 0).await;
    assert!(offset > 0);
    assert_eq!(tail.len(), 512 * 1024);
    assert!(tail.ends_with(b"tail-marker\r\n"));
    app.shutdown().await.unwrap();
    app.close().await.unwrap();

    for file in ["devdeck.sqlite", "devdeck.sqlite-wal"] {
        if let Ok(bytes) = fs::read(root.path().join(file)) {
            for forbidden in [value, key, "live-marker", "tail-marker"] {
                assert!(
                    !bytes
                        .windows(forbidden.len())
                        .any(|chunk| chunk == forbidden.as_bytes()),
                    "{forbidden} persisted"
                );
            }
        }
    }
}

#[tokio::test]
async fn cancel_profile_forces_owned_scope_cleanup_even_when_graceful_signal_fails() {
    cancel_with_graceful_signal_failure(false).await;
}

#[tokio::test]
async fn cancel_profile_kills_stalled_scope_command_and_escalates_within_deadline() {
    cancel_with_graceful_signal_failure(true).await;
}

async fn cancel_with_graceful_signal_failure(stalls: bool) {
    let hup_command = if stalls {
        "echo $$ > \"$0.pid\"; exec /bin/sleep 20"
    } else {
        "exit 1"
    };
    let root = tempfile::tempdir().unwrap();
    let (app, project) = fixture(root.path(), true).await;
    script(
        &root.path().join("ctl"),
        &format!(
            r#"#!/bin/sh
case "$2" in
    show) printf 'ActiveState=active\nInvocationID=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n';;
    kill|stop) printf '%s\n' "$*" >> "$(dirname "$0")/scope-operations";;
esac
case "$*" in *SIGHUP*) {hup_command};; esac
exit 0
"#
        ),
    );
    app.save_run_profile(&project, profile(Path::new("/bin/sleep"), &["20"], ""))
        .await
        .unwrap();
    let run = app
        .run_profile(&project, "Build", Default::default())
        .await
        .unwrap();
    let engine = app.engine();
    let pid = timeout(Duration::from_secs(4), async {
        loop {
            let current = engine.session(&run.id).unwrap();
            if current.state == SessionState::Running {
                break current.pid.unwrap();
            }
            assert!(!current.state.finished(), "{:?}", current.error);
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    timeout(Duration::from_secs(3), async {
        engine.stop(&run.id).await.unwrap();
        engine.join(&run.id).await.unwrap();
    })
    .await
    .unwrap();
    assert_eq!(
        engine.session(&run.id).unwrap().state,
        SessionState::Terminated
    );
    assert_eq!(engine.unreaped_scopes(), 0);
    assert!(!Path::new(&format!("/proc/{pid}")).exists());
    if stalls {
        let pid = fs::read_to_string(root.path().join("ctl.pid")).unwrap();
        assert!(!Path::new(&format!("/proc/{}", pid.trim())).exists());
    }
    let unit = format!("devdeck-{}.scope", run.id);
    let operations = fs::read_to_string(root.path().join("scope-operations")).unwrap();
    assert!(operations.contains(&format!(
        "--user kill --kill-whom=all --signal SIGHUP {unit}\n"
    )));
    assert!(operations.contains(&format!(
        "--user kill --kill-whom=all --signal SIGKILL {unit}\n"
    )));
    assert!(operations.contains(&format!("--user stop {unit}\n")));
    app.shutdown().await.unwrap();
    app.close().await.unwrap();
}
