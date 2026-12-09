use super::*;
use std::{fs, path::Path, process::Command};
use tokio::time::sleep;

mod stream_contract;

const START: &str = concat!(
    "{\"type\":\"thread.started\",\"thread_id\":\"fixture\"}\n",
    "{\"type\":\"turn.started\"}\n",
);
const COMPLETE: &str = "{\"type\":\"turn.completed\",\"usage\":{\"input_tokens\":1,\"cached_input_tokens\":0,\"output_tokens\":1}}\n";

fn success() -> String {
    format!("{START}{COMPLETE}")
}

fn git(path: &Path, args: &[&str]) {
    assert!(
        Command::new("/usr/bin/git")
            .current_dir(path)
            .env_clear()
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .args([
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid"
            ])
            .args(args)
            .output()
            .unwrap()
            .status
            .success()
    );
}

struct TestApp {
    root: TempDir,
    repo: std::path::PathBuf,
    app: App,
    project: String,
}

async fn test_app() -> TestApp {
    let root = tempfile::tempdir().unwrap();
    let repo = fixture_repo(root.path(), "project");
    let app = App::open(&root.path().join("app")).await.unwrap();
    let project = app
        .register_project(repo.to_str().unwrap())
        .await
        .unwrap()
        .id;
    TestApp {
        root,
        repo,
        app,
        project,
    }
}

fn fixture_repo(root: &Path, name: &str) -> std::path::PathBuf {
    let repo = root.join(name);
    fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    fs::write(repo.join("tracked"), "committed").unwrap();
    std::os::unix::fs::symlink("tracked", repo.join("link")).unwrap();
    git(&repo, &["add", "tracked", "link"]);
    // Populate a commit without using git commit or modifying the task checkout.
    let tree = Command::new("/usr/bin/git")
        .current_dir(&repo)
        .env_clear()
        .args(["write-tree"])
        .output()
        .unwrap();
    assert!(tree.status.success());
    let commit = Command::new("/usr/bin/git")
        .current_dir(&repo)
        .env_clear()
        .args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit-tree",
            std::str::from_utf8(&tree.stdout).unwrap().trim(),
            "-m",
            "Fixture",
        ])
        .output()
        .unwrap();
    assert!(commit.status.success());
    git(
        &repo,
        &[
            "update-ref",
            "HEAD",
            std::str::from_utf8(&commit.stdout).unwrap().trim(),
        ],
    );
    repo
}

fn fake(python: String) -> impl FnOnce(AiProvider, &Path) -> Result<sandbox::Provider> {
    move |_, _| {
        Ok(sandbox::Provider {
            program: "/usr/bin/python3".into(),
            args: vec!["-I".into(), "-c".into(), python],
            upstreams: &[],
        })
    }
}

async fn state(app: &App, project: &str) -> String {
    timeout(Duration::from_secs(8), async {
        loop {
            if let Some(attempt) = app.headless_attempts(project).await.unwrap().first()
                && !matches!(attempt.state.as_str(), "queued" | "running")
            {
                return attempt.state.clone();
            }
            sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .expect("attempt should reach a durable outcome")
}

#[tokio::test]
async fn headless_approved_snapshot_isolated_from_tree_and_host_network() {
    let TestApp {
        root,
        repo,
        app,
        project,
    } = test_app().await;
    fs::write(repo.join("tracked"), "dirty").unwrap();
    fs::write(repo.join("untracked"), "secret").unwrap();
    let outside = root.path().join("outside");
    let marker = format!("snapshot-fixture-{}", uuid::Uuid::new_v4());
    let python = format!(
        r#"
import errno, os, socket, subprocess, sys
prompt = sys.stdin.read()
assert prompt == 'synthetic\nprompt'
assert all(prompt not in arg for arg in sys.argv)
assert open('tracked').read() == 'committed'
assert os.path.islink('link')
assert open('link').read() == 'committed'
assert not os.path.exists('untracked')
assert not os.path.exists('.git')
with open('tracked', 'w') as file:
    file.write('only sandbox')
for path in ({outside:?}, '/usr/devdeck-headless-test', '/outside'):
    try:
        open(path, 'w')
    except OSError as error:
        assert error.errno in (errno.EPERM, errno.EROFS, errno.ENOENT), error
    else:
        raise AssertionError(path)
try:
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as probe:
        probe.connect(('192.0.2.1', 9))
except OSError as error:
    assert error.errno in (errno.EPERM, errno.EACCES, errno.ENETUNREACH, errno.EHOSTUNREACH)
else:
    raise AssertionError('external network available')
print({success:?}, end='', flush=True)
subprocess.run([{marker:?}, '0.25'], executable='/usr/bin/sleep', check=True)
"#,
        outside = outside.to_str().unwrap(),
        success = success()
    );
    let approval = app
        .prepare_headless_with(&project, AiProvider::Codex, fake(python))
        .await
        .unwrap();
    assert!(
        app.approve_headless("00000000-0000-4000-8000-000000000000", "wrong".into())
            .await
            .is_err()
    );
    assert!(app.headless_attempts(&project).await.unwrap().is_empty());
    let snapshot = app
        .headless
        .state
        .lock()
        .unwrap()
        .pending
        .as_ref()
        .unwrap()
        .root
        .path()
        .to_owned();
    assert!(
        fs::read_dir(snapshot.join("workspace"))
            .unwrap()
            .next()
            .is_none()
    );
    app.approve_headless(&approval.token, "synthetic\nprompt".into())
        .await
        .unwrap();
    assert!(
        app.approve_headless(&approval.token, "replay".into())
            .await
            .is_err()
    );
    wait_for_process(marker.as_bytes()).await;
    assert_eq!(state(&app, &project).await, "denied");
    let attempt = app
        .headless_attempts(&project)
        .await
        .unwrap()
        .pop()
        .unwrap();
    assert_eq!(attempt.base, approval.base);
    assert_eq!(fs::read_to_string(repo.join("tracked")).unwrap(), "dirty");
    assert_eq!(
        fs::read_to_string(repo.join("untracked")).unwrap(),
        "secret"
    );
    assert!(!outside.exists());
    assert!(!snapshot.exists());
    app.close().await.unwrap();
}

#[tokio::test]
async fn shutdown_cancels_an_in_flight_prepare_and_removes_its_copy() {
    let TestApp {
        root: _root,
        app,
        project,
        ..
    } = test_app().await;
    app.headless
        .stall_prepare
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let prepare = app.prepare_headless_with(&project, AiProvider::Codex, fake("import sys".into()));
    let shutdown = async {
        sleep(Duration::from_millis(500)).await;
        let started = std::time::Instant::now();
        app.shutdown().await.ok();
        started
    };
    let (result, started) = tokio::join!(prepare, shutdown);
    let Err(error) = result else {
        panic!("prepare must fail after shutdown");
    };
    let message = format!("{error:#}");
    assert!(message.contains("shutting down"), "{message}");
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "prepare must be cancelled promptly, not wait for the stall"
    );
    let root = app.headless.last_prepare_root.lock().unwrap().clone();
    assert!(root.is_some(), "prepare must have created its copy");
    assert!(
        !root.unwrap().exists(),
        "shutdown must remove the temporary copy"
    );
    app.close().await.unwrap();
}

#[tokio::test]
async fn headless_cancellation_reaps_session_detached_descendants() {
    let TestApp {
        root: _root,
        app,
        project,
        ..
    } = test_app().await;
    let marker = format!("headless-fixture-{}", uuid::Uuid::new_v4());
    let python = format!(
        r#"
import subprocess, sys, time
subprocess.Popen(['/usr/bin/sleep', '60'], start_new_session=True)
subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(60)', {marker:?}], start_new_session=True)
time.sleep(60)
"#
    );
    let approval = app
        .prepare_headless_with(&project, AiProvider::Codex, fake(python))
        .await
        .unwrap();
    app.approve_headless(&approval.token, "cancel fixture".into())
        .await
        .unwrap();
    let child = wait_for_process(marker.as_bytes()).await;
    app.cancel_headless(&approval.token).await.unwrap();
    assert!(!child.exists(), "detached process was not reaped");
    assert_eq!(state(&app, &project).await, "cancelled");
    app.close().await.unwrap();
}

#[tokio::test]
async fn headless_soft_denial_is_durable_without_retry() {
    let TestApp {
        root: _root,
        app,
        project,
        ..
    } = test_app().await;
    let stream = concat!(
        "{\"type\":\"init\",\"session_id\":\"fixture\"}\n",
        "{\"type\":\"tool_result\",\"status\":\"error\",\"error\":{\"code\":\"permission_denied\"}}\n",
        "{\"type\":\"result\",\"status\":\"success\"}\n",
    );
    let approval = app
        .prepare_headless_with(
            &project,
            AiProvider::Antigravity,
            fake(format!(
                "import sys; prompt = sys.stdin.read(); assert prompt.startswith('denial-'); assert all(prompt not in arg for arg in sys.argv); print({stream:?}, end='')"
            )),
        )
        .await
        .unwrap();
    app.approve_headless(&approval.token, format!("denial-{}", uuid::Uuid::new_v4()))
        .await
        .unwrap();
    assert_eq!(state(&app, &project).await, "denied");
    assert_eq!(app.headless_attempts(&project).await.unwrap().len(), 1);
    app.close().await.unwrap();
}

#[tokio::test]
async fn headless_stream_rejects_malformed_truncated_and_oversized_events() {
    let success = success();
    let malformed = format!("{success}not-json\n");
    let incomplete = format!("{START}{{\"type\":\"item.started\",\"item\":{{}}}}\n");
    let invalid_shape = format!("{START}{{\"type\":\"turn.completed\",\"usage\":{{}}}}\n");
    let oversized = format!(
        "{START}{{\"type\":\"error\",\"message\":\"{}\"}}\n{COMPLETE}",
        "x".repeat(130000 + 4096)
    );
    for invalid in [
        malformed.as_str(),
        success.trim_end(),
        &incomplete,
        &invalid_shape,
        &oversized,
        COMPLETE,
        &format!("{START}{START}{COMPLETE}"),
    ] {
        assert_eq!(
            stream::read(invalid.as_bytes(), AiProvider::Codex).await,
            Outcome::InvalidStream
        );
    }
    for malformed_agy in [
        "{\"type\":\"init\",\"session_id\":\"fixture\"}\n{\"type\":\"message\"}\n{\"type\":\"result\",\"status\":\"success\"}\n",
        "{\"type\":\"result\",\"status\":\"success\"}\n",
    ] {
        assert_eq!(
            stream::read(malformed_agy.as_bytes(), AiProvider::Antigravity).await,
            Outcome::InvalidStream
        );
    }
    assert_eq!(
        stream::read(success.as_bytes(), AiProvider::Codex).await,
        Outcome::Succeeded
    );
}

#[tokio::test]
async fn headless_restart_interrupts_in_flight_metadata_and_requires_new_approval() {
    let TestApp {
        root, app, project, ..
    } = test_app().await;
    let approval = app
        .prepare_headless_with(
            &project,
            AiProvider::Codex,
            fake("raise SystemExit(1)".into()),
        )
        .await
        .unwrap();
    app.store
        .start_headless(project.parse().unwrap(), "codex", &approval.base)
        .await
        .unwrap();
    app.close().await.unwrap();
    let app = App::open(&root.path().join("app")).await.unwrap();
    assert_eq!(state(&app, &project).await, "interrupted");
    assert!(
        app.approve_headless(&approval.token, "stale".into())
            .await
            .is_err()
    );
    assert_eq!(app.headless_attempts(&project).await.unwrap().len(), 1);
    app.close().await.unwrap();
}

#[tokio::test]
async fn headless_missing_runtime_containment_reports_unavailable_without_provider_launch() {
    let root = tempfile::tempdir().unwrap();
    sandbox::prepare_root(root.path()).unwrap();
    fs::remove_dir_all(root.path().join("workspace")).unwrap();
    let run =
        fake("raise SystemExit('provider must not run')".into())(AiProvider::Codex, root.path())
            .unwrap();
    let (_cancel, cancelled) = watch::channel(false);
    assert_eq!(
        sandbox::run(
            root.path(),
            AiProvider::Codex,
            &run,
            "",
            "not sent",
            cancelled
        )
        .await
        .unwrap()
        .outcome,
        Outcome::Unavailable
    );
}

/// An inherited GIT_INDEX_FILE must not change the fixture's write-tree.
#[test]
fn fixture_repo_ignores_inherited_git_environment() {
    let root = tempfile::tempdir().unwrap();
    let empty_index = root.path().join("empty-index");
    // SAFETY: this is the only test that changes the environment, and it restores it
    // before returning. Other fixture git calls clear their environment.
    unsafe { std::env::set_var("GIT_INDEX_FILE", &empty_index) };
    let repo = fixture_repo(root.path(), "project");
    unsafe { std::env::remove_var("GIT_INDEX_FILE") };
    let listing = Command::new("/usr/bin/git")
        .current_dir(&repo)
        .env_clear()
        .args(["ls-tree", "--name-only", "HEAD"])
        .output()
        .unwrap();
    assert!(listing.status.success());
    let names = String::from_utf8(listing.stdout).unwrap();
    assert!(names.lines().any(|name| name == "tracked"), "{names}");
}

#[test]
fn headless_snapshot_rejects_unsafe_paths() {
    for path in [
        b"../outside".as_slice(),
        b"/absolute",
        b"nested/.git/config",
    ] {
        let record = [
            b"100644 blob aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\t",
            path,
        ]
        .concat();
        assert!(snapshot::entry(&record).is_err());
    }
}

#[tokio::test]
async fn headless_proxy_denies_unapproved_authorities() {
    // Exercise the real broker with an upstream stub that cannot open a socket.
    // A wrong authority must be rejected before any upstream connection call.
    let TestApp {
        root: _root,
        app,
        project,
        ..
    } = test_app().await;
    let approval = app
        .prepare_headless_with(
            &project,
            AiProvider::Codex,
            fake(format!("print({:?}, end='')", success())),
        )
        .await
        .unwrap();
    let broker = app
        .headless
        .state
        .lock()
        .unwrap()
        .pending
        .as_ref()
        .unwrap()
        .root
        .path()
        .join("broker");
    let check = r#"
import asyncio, socket, ssl, sys
script = sys.argv[1]
sys.argv = ['proxy.py', 'proxy', 'api.openai.com:443']
requests = []
connections = []

class Writer:
    def __init__(self):
        self.data = bytearray()
        self.closed = False

    def write(self, data):
        self.data.extend(data)

    async def drain(self):
        pass

    def can_write_eof(self):
        return False

    def close(self):
        self.closed = True

relay = Writer()

async def upstream(host, port, **kwargs):
    connections.append((host, port))
    reader = asyncio.StreamReader()
    reader.feed_data(b'synthetic upstream')
    reader.feed_eof()
    return reader, relay

asyncio.open_connection = upstream
scope = {'__name__': 'broker'}
exec(compile(script, 'proxy.py', 'exec'), scope)
denials = []
record_denial = scope['denied']
def deny():
    denials.append(True)
    record_denial()
scope['denied'] = deny

def hello(host):
    incoming, outgoing = ssl.MemoryBIO(), ssl.MemoryBIO()
    session = ssl.create_default_context().wrap_bio(incoming, outgoing, server_hostname=host)
    try:
        session.do_handshake()
    except ssl.SSLWantReadError:
        return outgoing.read()
    raise AssertionError('unexpected completed handshake')

async def request(authority, payload=b''):
    reader = asyncio.StreamReader()
    reader.feed_data(f'CONNECT {authority} HTTP/1.1\r\n\r\n'.encode() + payload)
    reader.feed_eof()
    writer = Writer()
    await scope['connect'](reader, writer)
    assert writer.closed
    return writer.data

async def check():
    async def resolve(host, port, **kwargs):
        requests.append((host, port))
        return [(socket.AF_INET, 0, 0, '', (ip, 443))
                for ip in ('127.0.0.1', '169.254.169.254', '93.184.216.34')]
    asyncio.get_running_loop().getaddrinfo = resolve
    for authority in ('example.invalid:443', 'api.openai.com:80', 'api.openai.com:443@evil.invalid:443'):
        assert (await request(authority)).startswith(b'HTTP/1.1 403')
    authority = 'api.openai.com:443'
    for payload in (hello('other.invalid'), b'GET / HTTP/1.1\r\n\r\n', b'', b'\x16\x03'):
        await request(authority, payload)
    assert len(denials) == 7
    assert requests == connections == []
    packet = hello('api.openai.com')
    # Split the handshake over two records; both must reach the upstream intact.
    first = packet[:3] + (2).to_bytes(2, 'big') + packet[5:7]
    second = packet[:3] + (len(packet) - 7).to_bytes(2, 'big') + packet[7:]
    wire = first + second
    assert (await request(authority, wire)).endswith(b'synthetic upstream')
    assert requests == [('api.openai.com', 443)]
    assert connections == [('93.184.216.34', 443)]
    assert relay.data == wire and relay.closed
    assert len(denials) == 7
asyncio.run(check())
"#;
    let output = timeout(
        Duration::from_secs(3),
        tokio::process::Command::new("/usr/bin/python3")
            .env_clear()
            .current_dir(broker)
            .args(["-I", "-c", check, include_str!("proxy.py")])
            .kill_on_drop(true)
            .output(),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    app.approve_headless(&approval.token, "broker fixture".into())
        .await
        .unwrap();
    assert_eq!(state(&app, &project).await, "denied");
    app.close().await.unwrap();
}

#[tokio::test]
async fn headless_aggregate_stream_limit_rejects_individually_valid_lines() {
    let event = format!(
        "{{\"type\":\"item.completed\",\"item\":{{\"id\":\"fixture\",\"type\":\"agent_message\",\"text\":\"{}\"}}}}\n",
        "x".repeat(65536)
    );
    // Each item keeps a unique id so every line is a valid, distinct item.
    let unique = |count: usize| -> String {
        (0..count)
            .map(|index| event.replace("\"fixture\"", &format!("\"fixture{index}\"")))
            .collect()
    };
    let below = format!("{START}{}{COMPLETE}", unique(32));
    assert_eq!(
        stream::read(below.as_bytes(), AiProvider::Codex).await,
        Outcome::Succeeded
    );
    let beyond = format!("{START}{}{COMPLETE}", unique(512));
    assert_eq!(
        stream::read(beyond.as_bytes(), AiProvider::Codex).await,
        Outcome::InvalidStream
    );
}

#[tokio::test]
async fn headless_private_prompt_and_sensitive_values_never_enter_argv_or_sqlite() {
    const AMBIENT: &str = "DEVDECK_TEST_HEADLESS_AMBIENT";
    if std::env::var_os(AMBIENT).is_none() {
        // Start a fresh App process with a fixture environment, avoiding
        // mutation of process-global environment in the parallel test suite.
        let result = tokio::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "headless::tests::headless_private_prompt_and_sensitive_values_never_enter_argv_or_sqlite",
            ])
            .env(AMBIENT, format!("environment-{}", uuid::Uuid::new_v4()))
            .kill_on_drop(true)
            .output()
            .await
            .unwrap();
        let stdout = String::from_utf8_lossy(&result.stdout);
        assert!(
            result.status.success() && stdout.contains("1 passed"),
            "{stdout}"
        );
        return;
    }
    let environment = std::env::var(AMBIENT).unwrap();
    let TestApp {
        root, app, project, ..
    } = test_app().await;
    let prompt = format!("prompt-{}", uuid::Uuid::new_v4());
    let transcript = format!("transcript-{}", uuid::Uuid::new_v4());
    let credential = format!("credential-{}", uuid::Uuid::new_v4());
    let program_marker = format!("argv-fixture-{}", uuid::Uuid::new_v4());
    let output = format!(
        "{START}{{\"type\":\"item.completed\",\"item\":{{\"id\":\"fixture\",\"type\":\"agent_message\",\"text\":\"{transcript}\"}}}}\n{COMPLETE}"
    );
    let fixture = format!(
        r#"
import os, subprocess, sys
prompt = sys.stdin.read()
assert len(prompt) > 36 and prompt.startswith('prompt-')
assert os.environ['OPENAI_API_KEY'].startswith('credential-')
assert {AMBIENT:?} not in os.environ
print({output:?}, end='', flush=True)
subprocess.run([sys.executable, '-c', 'import time; time.sleep(0.3)', {program_marker:?}], check=True)
"#
    );
    let approval = app
        .prepare_headless_with(&project, AiProvider::Codex, fake(fixture))
        .await
        .unwrap();
    let secret = credential.clone();
    app.approve_headless_with(&approval.token, prompt.clone(), move |_| secret)
        .await
        .unwrap();
    wait_for_process(program_marker.as_bytes()).await;
    for entry in fs::read_dir("/proc").unwrap().filter_map(Result::ok) {
        if let Ok(argv) = fs::read(entry.path().join("cmdline")) {
            assert!(
                !argv
                    .windows(prompt.len())
                    .any(|part| part == prompt.as_bytes())
            );
        }
    }
    assert_eq!(state(&app, &project).await, "succeeded");
    let secrets = [&prompt, &transcript, &credential, &environment];
    let data = root.path().join("app");
    let verify_database = || {
        assert!(data.join("devdeck.sqlite").is_file());
        for entry in fs::read_dir(&data).unwrap().map(Result::unwrap) {
            if entry
                .file_name()
                .to_string_lossy()
                .starts_with("devdeck.sqlite")
            {
                let bytes = match fs::read(entry.path()) {
                    Ok(bytes) => bytes,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(error) => panic!("read SQLite file: {error}"),
                };
                for secret in secrets {
                    assert!(
                        !bytes
                            .windows(secret.len())
                            .any(|part| part == secret.as_bytes())
                    );
                }
            }
        }
    };
    verify_database();
    app.close().await.unwrap();
    verify_database();
    assert!(installed_provider(AiProvider::Antigravity, root.path()).is_err());
}

async fn wait_for_process(marker: &[u8]) -> std::path::PathBuf {
    timeout(Duration::from_secs(6), async {
        loop {
            let found = fs::read_dir("/proc")
                .unwrap()
                .filter_map(Result::ok)
                .find_map(|entry| {
                    let argv = fs::read(entry.path().join("cmdline")).ok()?;
                    argv.split(|byte| *byte == 0)
                        .any(|arg| arg == marker)
                        .then(|| entry.path())
                });
            if let Some(process) = found {
                break process;
            }
            sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("synthetic process must actually be running")
}

#[tokio::test]
async fn headless_policy_denials_from_descendants_override_provider_success() {
    let TestApp {
        root: _root,
        app,
        project,
        ..
    } = test_app().await;
    for action in [
        "import os; os.mkdir('/missing/parent/outside')",
        "import socket; socket.socket(socket.AF_UNIX)",
    ] {
        let marker = format!("policy-fixture-{}", uuid::Uuid::new_v4());
        let fixture = format!(
            r#"
import subprocess, sys
child = subprocess.run([sys.executable, '-I', '-c', {action:?}], capture_output=True)
assert child.returncode != 0
print({success:?}, end='', flush=True)
subprocess.run([{marker:?}, '0.25'], executable='/usr/bin/sleep', check=True)
"#,
            success = success(),
        );
        let approval = app
            .prepare_headless_with(&project, AiProvider::Codex, fake(fixture))
            .await
            .unwrap();
        app.approve_headless(&approval.token, "policy fixture".into())
            .await
            .unwrap();
        wait_for_process(marker.as_bytes()).await;
        assert_eq!(state(&app, &project).await, "denied");
    }
    app.close().await.unwrap();
}

#[tokio::test]
async fn headless_cancel_during_setup_reaps_namespace_before_recording() {
    let TestApp {
        root: _root,
        app,
        project,
        ..
    } = test_app().await;
    let marker = format!("bootstrap-probe-{}", uuid::Uuid::new_v4());
    let probe = format!(
        "import subprocess; subprocess.run([{marker:?}, '60'], executable='/usr/bin/sleep')"
    );
    let approval = app
        .prepare_headless_with(&project, AiProvider::Codex, move |kind, root| {
            // Replace only the fixture's preflight to stop before READY.
            fs::write(root.join("provider/audit.py"), probe)?;
            fake("raise AssertionError('unexpected provider')".into())(kind, root)
        })
        .await
        .unwrap();
    let id = app
        .approve_headless(&approval.token, "setup fixture".into())
        .await
        .unwrap();
    let preflight = wait_for_process(marker.as_bytes()).await;
    app.cancel_headless(&id).await.unwrap();
    assert!(!preflight.exists());
    assert_eq!(state(&app, &project).await, "cancelled");
    app.close().await.unwrap();
}

#[tokio::test]
async fn headless_cancel_during_teardown_forces_and_reaps_pid_namespace() {
    let TestApp {
        root: _root,
        app,
        project,
        ..
    } = test_app().await;
    let marker = format!("teardown-fixture-{}", uuid::Uuid::new_v4());
    let fixture = format!(
        r#"
import os, subprocess, sys, time
print({success:?}, end='', flush=True)
os.close(1)
subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(60)', {marker:?}],
                 stdout=subprocess.DEVNULL, start_new_session=True)
time.sleep(60)
"#,
        success = success(),
    );
    let approval = app
        .prepare_headless_with(&project, AiProvider::Codex, fake(fixture))
        .await
        .unwrap();
    let snapshot = app
        .headless
        .state
        .lock()
        .unwrap()
        .pending
        .as_ref()
        .unwrap()
        .root
        .path()
        .to_owned();
    let id = app
        .approve_headless(&approval.token, "teardown fixture".into())
        .await
        .unwrap();
    let descendant = wait_for_process(marker.as_bytes()).await;
    let init = fs::read_dir("/proc")
        .unwrap()
        .filter_map(Result::ok)
        .find_map(|entry| {
            let argv = fs::read(entry.path().join("cmdline")).ok()?;
            let status = fs::read_to_string(entry.path().join("status")).ok()?;
            (argv
                .split(|byte| *byte == 0)
                .any(|arg| arg == snapshot.as_os_str().as_encoded_bytes())
                && status
                    .lines()
                    .any(|line| line.starts_with("NSpid:") && line.ends_with("\t1")))
            .then(|| entry.path())
        })
        .expect("running namespace init");
    assert!(
        Command::new("/usr/bin/kill")
            .args(["-STOP", init.file_name().unwrap().to_str().unwrap()])
            .status()
            .unwrap()
            .success()
    );
    app.cancel_headless(&id).await.unwrap();
    assert!(!init.exists());
    assert!(!descendant.exists());
    assert_eq!(state(&app, &project).await, "cancelled");
    app.close().await.unwrap();
}

#[tokio::test]
async fn headless_provider_cannot_read_parent_session_key() {
    checked_policy_fixture(
        r#"
import ctypes, errno, platform
libc = ctypes.CDLL(None, use_errno=True)
add_key, request_key, keyctl = (248, 249, 250) if platform.machine() == 'x86_64' else (217, 218, 219)
# Use no payload or output buffer and never request creation of a keyring.
# KEYCTL_READ with KEY_SPEC_SESSION_KEYRING would otherwise query its size.
for number, args in ((keyctl, (11, -3, 0, 0)), (add_key, (0, 0, 0, 0, 0)),
                     (request_key, (0, 0, 0, 0))):
    assert libc.syscall(number, *args) == -1
    assert ctypes.get_errno() == errno.EPERM
"#,
    )
    .await;
}

#[tokio::test]
async fn headless_provider_crash_has_no_core_dump() {
    let TestApp {
        root: _root,
        app,
        project,
        ..
    } = test_app().await;
    let fixture = format!(
        r#"
import os, resource, signal, sys
assert resource.getrlimit(resource.RLIMIT_CORE) == (1, 1)
pid = os.fork()
if pid == 0:
    # Exercise an exec in a descendant and observe the actual kernel wait status.
    os.execv(sys.executable, [sys.executable, '-I', '-c', 'import os; os.abort()'])
_, status = os.waitpid(pid, 0)
assert os.WIFSIGNALED(status) and os.WTERMSIG(status) == signal.SIGABRT
assert not os.WCOREDUMP(status)
assert set(os.listdir('.')) == {{'tracked', 'link'}}
print({:?}, end='')
"#,
        success(),
    );
    let approval = app
        .prepare_headless_with(&project, AiProvider::Codex, fake(fixture))
        .await
        .unwrap();
    app.approve_headless(&approval.token, "crash fixture".into())
        .await
        .unwrap();
    assert_eq!(state(&app, &project).await, "succeeded");
    app.close().await.unwrap();
}

#[tokio::test]
async fn headless_provider_cannot_change_core_limit() {
    checked_policy_fixture(
        r#"
import ctypes, errno, platform, resource
assert resource.getrlimit(resource.RLIMIT_CORE) == (1, 1)
libc = ctypes.CDLL(None, use_errno=True)
limit = (ctypes.c_ulong * 2)(0, 0)
setrlimit, prlimit = (160, 302) if platform.machine() == 'x86_64' else (164, 261)
for number, args in ((setrlimit, (resource.RLIMIT_CORE, ctypes.byref(limit))),
                     (prlimit, (0, resource.RLIMIT_CORE, ctypes.byref(limit), 0))):
    assert libc.syscall(number, *args) == -1
    assert ctypes.get_errno() == errno.EPERM
assert resource.getrlimit(resource.RLIMIT_CORE) == (1, 1)
"#,
    )
    .await;
}

#[tokio::test]
async fn headless_kernel_xattr_removal_denial_overrides_codex_success() {
    checked_policy_fixture(
        r#"
import ctypes, errno, os
name = b'user.devdeck-fixture'
libc = ctypes.CDLL(None, use_errno=True)
os.setxattr('tracked', name, b'fixture')
os.removexattr('tracked', name)
os.setxattr('tracked', name, b'fixture')
assert libc.syscall(466, -100, b'tracked', 0, name) == 0
# Even a failed removal of an absent attribute must be surfaced as a policy denial.
for path in (b'/provider/audit.py', b'/workspace/project/../../provider/audit.py'):
    assert libc.removexattr(path, name) == -1
    assert ctypes.get_errno() == errno.EPERM
    assert libc.syscall(466, -100, path, 0, name) == -1
    assert ctypes.get_errno() == errno.EPERM
"#,
    )
    .await;
}

async fn checked_policy_fixture(body: &str) {
    let TestApp {
        root: _root,
        app,
        project,
        ..
    } = test_app().await;
    let marker = format!("checked-policy-{}", uuid::Uuid::new_v4());
    let fixture = format!(
        "{body}\nimport subprocess\nprint({:?}, end='', flush=True)\nsubprocess.run([{marker:?}, '0.25'], executable='/usr/bin/sleep', check=True)",
        success(),
    );
    let approval = app
        .prepare_headless_with(&project, AiProvider::Codex, fake(fixture))
        .await
        .unwrap();
    app.approve_headless(&approval.token, "policy fixture".into())
        .await
        .unwrap();
    wait_for_process(marker.as_bytes()).await;
    assert_eq!(state(&app, &project).await, "denied");
    app.close().await.unwrap();
}

#[tokio::test]
async fn headless_production_relay_reaches_synthetic_broker_upstream() {
    check_production_relay("api.openai.com:443", "succeeded").await;
}

#[tokio::test]
async fn headless_production_relay_surfaces_broker_policy_denial() {
    check_production_relay("unexpected.invalid:443", "denied").await;
}

async fn check_production_relay(authority: &str, expected: &str) {
    let TestApp {
        root: _root,
        app,
        project,
        ..
    } = test_app().await;
    let marker = format!("relay-fixture-{}", uuid::Uuid::new_v4());
    let fixture = format!(
        r#"
import os, socket, ssl, subprocess
assert os.environ['HTTPS_PROXY'] == 'http://127.0.0.1:17831'
with socket.create_connection(('127.0.0.1', 17831), timeout=3) as proxy:
    authority = {authority:?}
    proxy.sendall(f'CONNECT {{authority}} HTTP/1.1\r\n\r\n'.encode())
    with proxy.makefile('rb') as reply:
        status = reply.readline()
        while reply.readline().strip():
            pass
        if authority == 'api.openai.com:443':
            assert status.startswith(b'HTTP/1.1 200 '), status
            incoming, outgoing = ssl.MemoryBIO(), ssl.MemoryBIO()
            client = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT).wrap_bio(
                incoming, outgoing, server_hostname='api.openai.com')
            try:
                client.do_handshake()
            except ssl.SSLWantReadError:
                proxy.sendall(outgoing.read())
            proxy.shutdown(socket.SHUT_WR)
            assert reply.read() == b'fixture upstream'
        else:
            assert status.startswith(b'HTTP/1.1 403 '), status
print({:?}, end='', flush=True)
subprocess.run([{marker:?}, '0.25'], executable='/usr/bin/sleep', check=True)
"#,
        success(),
    );
    let approval = app
        .prepare_headless_with(&project, AiProvider::Codex, move |kind, root| {
            // Run the production broker entry point with an in-memory upstream.
            // Both DNS and TCP dial functions fail if the fixture calls them.
            let broker = include_str!("proxy.py");
            let (implementation, entry) = broker
                .split_once("if __name__ == \"__main__\":")
                .context("Missing broker entry point")?;
            let stub = r#"
def unexpected(*args, **kwargs):
    raise AssertionError('unexpected network access')

socket.getaddrinfo = unexpected
asyncio.open_connection = unexpected

class Upstream:
    def write(self, data):
        assert data.startswith(b'\x16\x03') and len(data) > 5

    async def drain(self):
        pass

    def can_write_eof(self):
        return False

    def close(self):
        pass

async def dial(host):
    assert host == 'api.openai.com'
    reader = asyncio.StreamReader()
    reader.feed_data(b'fixture upstream')
    reader.feed_eof()
    return reader, Upstream()
"#;
            fs::write(
                root.join("provider/proxy.py"),
                format!("{implementation}{stub}\nif __name__ == \"__main__\":{entry}"),
            )?;
            let mut provider = fake(fixture)(kind, root)?;
            provider.upstreams = &["api.openai.com:443"];
            Ok(provider)
        })
        .await
        .unwrap();
    app.approve_headless_with(&approval.token, "relay fixture".into(), |_| String::new())
        .await
        .unwrap();
    wait_for_process(marker.as_bytes()).await;
    assert_eq!(state(&app, &project).await, expected);
    app.close().await.unwrap();
}

#[tokio::test]
async fn headless_discarded_approval_cannot_launch_provider() {
    let TestApp {
        root: _root,
        app,
        project,
        ..
    } = test_app().await;
    let approval = app
        .prepare_headless_with(
            &project,
            AiProvider::Codex,
            fake(format!("print({:?}, end='')", success())),
        )
        .await
        .unwrap();
    app.cancel_headless(&approval.token).await.unwrap();
    assert!(
        app.approve_headless(&approval.token, "discarded fixture".into())
            .await
            .is_err()
    );
    assert!(app.headless_attempts(&project).await.unwrap().is_empty());
    app.close().await.unwrap();
}

mod scheduler;

#[tokio::test]
async fn headless_discarding_an_expired_snapshot_succeeds_and_allows_fresh_preparation() {
    let TestApp {
        root: _root,
        app,
        project,
        ..
    } = test_app().await;
    let approval = app
        .prepare_headless_with(&project, AiProvider::Codex, fake(success()))
        .await
        .unwrap();
    app.cancel_headless(&approval.token).await.unwrap();
    // The snapshot is now gone from the pending slot, the queue and the workers: the same
    // state the five-minute expiry leaves. Discarding it again must succeed (TASK-021 review
    // 1128 regression: base cleared the approval form whatever the discard outcome).
    app.cancel_headless(&approval.token).await.unwrap();
    app.cancel_headless(&uuid::Uuid::new_v4().to_string())
        .await
        .unwrap();
    // Numeric handles name attempts or tasks; an unmatched one stays an error.
    assert!(app.cancel_headless("4242").await.is_err());
    assert!(app.cancel_headless("not-a-snapshot").await.is_err());
    // Only the canonical hyphenated form issued by preparation counts as a snapshot token.
    assert!(
        app.cancel_headless("00000000000000000000000000000001")
            .await
            .is_err()
    );
    let fresh = app
        .prepare_headless_with(&project, AiProvider::Codex, fake(success()))
        .await
        .unwrap();
    assert_ne!(fresh.token, approval.token);
    app.cancel_headless(&fresh.token).await.unwrap();
    app.close().await.unwrap();
}

/// Live Codex smoke (TASK-023). Ignored by default; run only by
/// `tools/devdeck_verify/task-023-live.py` on the host with `DEVDECK_LIVE_SMOKE=1`.
/// It drives the shipped headless runtime with the real installed provider, a synthetic
/// repository named by `DEVDECK_LIVE_SMOKE_REPO`, and a fixed synthetic prompt. It prints
/// only one outcome line: no transcript, no environment, no paths.
#[tokio::test]
#[ignore = "live provider smoke; run only by tools/devdeck_verify/task-023-live.py"]
async fn headless_live_codex_smoke() {
    if std::env::var("DEVDECK_LIVE_SMOKE").as_deref() != Ok("1") {
        println!("DEVDECK_LIVE_SMOKE provider=codex state=skipped");
        return;
    }
    let repo = std::path::PathBuf::from(
        std::env::var("DEVDECK_LIVE_SMOKE_REPO")
            .expect("DEVDECK_LIVE_SMOKE_REPO names the synthetic repository"),
    );
    let root = tempfile::tempdir().unwrap();
    let app = App::open(&root.path().join("app")).await.unwrap();
    let project = app
        .register_project(repo.to_str().unwrap())
        .await
        .unwrap()
        .id;
    let Ok(approval) = app.prepare_headless(&project, AiProvider::Codex).await else {
        println!("DEVDECK_LIVE_SMOKE provider=codex state=prepareFailed");
        app.close().await.unwrap();
        return;
    };
    app.approve_headless(&approval.token, "Reply with the single word READY.".into())
        .await
        .unwrap();
    let state = timeout(Duration::from_secs(600), async {
        loop {
            if let Some(attempt) = app.headless_attempts(&project).await.unwrap().first()
                && !matches!(attempt.state.as_str(), "queued" | "running")
            {
                return attempt.state.clone();
            }
            sleep(Duration::from_millis(250)).await;
        }
    })
    .await
    .expect("live attempt should reach a durable outcome");
    println!("DEVDECK_LIVE_SMOKE provider=codex state={state}");
    app.close().await.unwrap();
}

mod patch_review;

mod settlement;
mod teardown;
