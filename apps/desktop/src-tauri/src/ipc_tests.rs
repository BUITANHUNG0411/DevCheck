use super::{App, Core, active_app, finish_shutdown, with_commands};
use std::{path::PathBuf, process::Command, time::Duration};
use tauri::{
    Manager, WebviewWindow, WebviewWindowBuilder,
    async_runtime::{block_on, spawn},
    ipc::InvokeBody,
    test::{INVOKE_KEY, MockRuntime, get_ipc_response, mock_builder},
    webview::InvokeRequest,
};

struct Database(PathBuf);

impl Database {
    fn new() -> Self {
        let unique = devdeck_terminal::Session::new(
            "test",
            devdeck_terminal::Launch::shell("/tmp".into(), "/bin/sh".into()),
        );
        let path = std::env::temp_dir().join(format!("devdeck-ipc-{}", unique.id));
        std::fs::create_dir(&path).unwrap();
        let database = Self(path);
        block_on(async { App::open(&database.0).await.unwrap().close().await.unwrap() });
        database.sql(
            r#"
import json
for index in range(51):
    id = f'finished-{index:02}'
    record = dict(id=id, name='original', state='exited', createdAt=index, lastActivity=index,
                  launch=dict(executable='/bin/sh', args=[], cwd='/tmp', kind='shell'))
    conn.execute("INSERT INTO terminal_sessions VALUES (?, 'exited', ?, ?, 2)",
                 (id, index, json.dumps(record)))
"#,
        );
        database
    }

    fn sql(&self, script: &str) {
        let output = Command::new("python3")
            .args(["-c", &format!(
                "import sqlite3, sys\nconn = sqlite3.connect(sys.argv[1])\n{script}\nconn.commit()"
            )])
            .arg(self.0.join("devdeck.sqlite"))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn window(&self, app: &tauri::App<MockRuntime>, label: &str) -> WebviewWindow<MockRuntime> {
        WebviewWindowBuilder::new(app, label, Default::default())
            .data_directory(self.0.join(label))
            .build()
            .unwrap()
    }

    fn host(&self) -> tauri::App<MockRuntime> {
        let core = block_on(App::open(&self.0)).unwrap();
        with_commands(mock_builder())
            .manage(Core::new(Some(std::sync::Arc::new(core))))
            .build(tauri::generate_context!())
            .unwrap()
    }
}

impl Drop for Database {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

fn invoke(
    window: &WebviewWindow<MockRuntime>,
    command: &str,
    json: &str,
) -> Result<tauri::ipc::InvokeResponseBody, String> {
    get_ipc_response(
        window,
        InvokeRequest {
            cmd: command.into(),
            callback: tauri::ipc::CallbackFn(0),
            error: tauri::ipc::CallbackFn(1),
            url: "tauri://localhost".parse().unwrap(),
            body: InvokeBody::Json(json.parse().unwrap()),
            headers: Default::default(),
            invoke_key: INVOKE_KEY.into(),
        },
    )
    .map_err(|error| error.as_str().unwrap().into())
}

#[test]
fn workspace_ipc_is_allowed_only_in_main_and_plugins_are_denied() {
    let database = Database::new();
    let app = database.host();
    let main = database.window(&app, "main");
    let other = database.window(&app, "other");
    assert!(invoke(&main, "terminal_list", "{}").is_ok());
    for (window, command) in [(&other, "terminal_list"), (&main, "plugin:window|close")] {
        let err = invoke(window, command, "{}").unwrap_err();
        assert!(err.contains("not allowed"), "{err}");
    }
    block_on(finish_shutdown(&app.state::<Core>())).unwrap();
}

#[test]
fn rename_ipc_returns_sqlite_commit_failure_and_keeps_the_old_name() {
    let database = Database::new();
    database.sql(
        r#"
conn.executescript("""
CREATE TABLE parent (id INTEGER PRIMARY KEY);
CREATE TABLE child (parent INTEGER REFERENCES parent(id) DEFERRABLE INITIALLY DEFERRED);
CREATE TRIGGER reject_rename AFTER UPDATE ON terminal_sessions
WHEN json_extract(NEW.metadata, '$.name') = 'denied'
BEGIN INSERT INTO child VALUES (1); END;
""")
"#,
    );
    let app = database.host();
    let main = database.window(&app, "main");
    invoke(
        &main,
        "terminal_rename",
        r#"{"id":"finished-50","name":"saved"}"#,
    )
    .unwrap();
    let error = invoke(
        &main,
        "terminal_rename",
        r#"{"id":"finished-50","name":"denied"}"#,
    )
    .unwrap_err();
    assert!(error.contains("FOREIGN KEY constraint failed"), "{error}");
    let page: Vec<devdeck_terminal::Session> = invoke(&main, "terminal_history", "{}")
        .unwrap()
        .deserialize()
        .unwrap();
    assert_eq!(page[0].name, "saved");
    block_on(finish_shutdown(&app.state::<Core>())).unwrap();
}

#[test]
fn history_ipc_returns_fifty_records_then_uses_the_last_record_as_cursor() {
    let database = Database::new();
    let app = database.host();
    let main = database.window(&app, "main");
    let response = invoke(&main, "terminal_history", r#"{"after":null}"#).unwrap();
    let page: Vec<devdeck_terminal::Session> = response.clone().deserialize().unwrap();
    assert_eq!(
        page.iter()
            .map(|session| session.id.clone())
            .collect::<Vec<_>>(),
        (1..=50)
            .rev()
            .map(|index| format!("finished-{index:02}"))
            .collect::<Vec<_>>()
    );
    let json = InvokeBody::Json(response.deserialize().unwrap());
    let InvokeBody::Json(json) = json else {
        panic!("Expected JSON history response")
    };
    let next: Vec<devdeck_terminal::Session> = invoke(
        &main,
        "terminal_history",
        &format!(r#"{{"after":{}}}"#, json[49]),
    )
    .unwrap()
    .deserialize()
    .unwrap();
    assert_eq!(next.len(), 1);
    assert_eq!(next[0].id, "finished-00");
    block_on(finish_shutdown(&app.state::<Core>())).unwrap();
}

#[test]
fn native_shutdown_waits_for_a_pending_rename_and_releases_ownership() {
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;
    use std::thread;

    let database = Database::new();
    let app = database.host();
    let mut writer_lock = Command::new("python3")
        .args(["-c", "import sqlite3, sys\nconn = sqlite3.connect(sys.argv[1])\nconn.execute('BEGIN IMMEDIATE')\nprint('locked', flush=True)\nsys.stdin.read()"])
        .arg(database.0.join("devdeck.sqlite"))
        .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut ready = String::new();
    BufReader::new(writer_lock.stdout.take().unwrap())
        .read_line(&mut ready)
        .unwrap();
    assert_eq!(ready.trim(), "locked");
    let main = database.window(&app, "main");
    let handle = app.handle().clone();
    thread::scope(|threads| {
        let rename = threads.spawn(move || {
            invoke(
                &main,
                "terminal_rename",
                r#"{"id":"finished-50","name":"saved during close"}"#,
            )
        });
        thread::sleep(Duration::from_millis(100));
        let shutdown = spawn(async move { finish_shutdown(&handle.state::<Core>()).await });
        thread::sleep(Duration::from_millis(100));
        let waiting = !shutdown.inner().is_finished();
        drop(writer_lock.stdin.take());
        assert!(writer_lock.wait().unwrap().success());
        rename.join().unwrap().unwrap();
        block_on(shutdown).unwrap().unwrap();
        assert!(waiting, "Shutdown finished while SQLite was locked");
    });
    block_on(async {
        let reopened = App::open(&database.0).await.unwrap();
        assert_eq!(
            reopened.history_page(None).await.unwrap()[0].name,
            "saved during close"
        );
        reopened.close().await.unwrap();
    });
}

#[test]
fn project_ipc_validates_arguments_in_main_and_denies_other_windows() {
    use devdeck_core::{
        git::GitInspection,
        projects::{Discovery, Project},
    };

    let database = Database::new();
    let app = database.host();
    let main = database.window(&app, "main");
    let other = database.window(&app, "other");
    let path = database.0.join("project");
    std::fs::create_dir(&path).unwrap();
    let path_arg = format!(r#"{{"path":{:?}}}"#, path.to_str().unwrap());
    let root_arg = format!(r#"{{"root":{:?}}}"#, database.0.to_str().unwrap());
    for (command, args) in [
        ("project_list", "{}"),
        ("project_register", &path_arg),
        ("project_discover", &root_arg),
        ("project_git_status", r#"{"id":"1"}"#),
        ("project_launch", r#"{"id":"1"}"#),
    ] {
        let error = invoke(&other, command, args).unwrap_err();
        assert!(error.contains("not allowed"), "{error}");
    }
    let error = invoke(&main, "project_register", r#"{"path":"relative"}"#).unwrap_err();
    assert!(error.contains("absolute directory"), "{error}");
    let oversized = format!(r#"{{"root":"/{}"}}"#, "a".repeat(4095));
    let error = invoke(&main, "project_discover", &oversized).unwrap_err();
    assert!(error.contains("Invalid project path"), "{error}");

    let found: Discovery = invoke(&main, "project_discover", &root_arg)
        .unwrap()
        .deserialize()
        .unwrap();
    assert!(
        found
            .paths
            .contains(&path.canonicalize().unwrap().to_str().unwrap().to_owned())
    );
    let created: Project = invoke(&main, "project_register", &path_arg)
        .unwrap()
        .deserialize()
        .unwrap();
    assert!(created.available);
    let id = format!(r#"{{"id":"{}"}}"#, created.id);
    let error = invoke(&main, "project_git_status", r#"{"id":"../project"}"#).unwrap_err();
    assert!(error.contains("Invalid project ID"), "{error}");
    let git: GitInspection = invoke(&main, "project_git_status", &id)
        .unwrap()
        .deserialize()
        .unwrap();
    assert_eq!(git, GitInspection::NotRepository);
    std::fs::remove_dir(&path).unwrap();
    let listed: Vec<Project> = invoke(&main, "project_list", "{}")
        .unwrap()
        .deserialize()
        .unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, created.id);
    assert_eq!(listed[0].path, created.path);
    assert!(!listed[0].available);
    let git: GitInspection = invoke(&main, "project_git_status", &id)
        .unwrap()
        .deserialize()
        .unwrap();
    assert_eq!(git, GitInspection::DirectoryUnavailable);
    let error = invoke(&main, "project_launch", &id).unwrap_err();
    assert!(
        error.contains("Project directory is unavailable"),
        "{error}"
    );
    block_on(finish_shutdown(&app.state::<Core>())).unwrap();
}

#[test]
fn run_profile_ipc_is_main_only_and_validates_before_launch() {
    let database = Database::new();
    database.sql("conn.execute(\"INSERT INTO projects VALUES (1, '/tmp')\")");
    let app = database.host();
    let main = database.window(&app, "main");
    let other = database.window(&app, "other");
    let profile = r#"{"project":"1","profile":{"name":"Compile","executable":"/bin/false","args":["a b",""],"directory":""}}"#;
    invoke(&main, "run_profile_save", profile).unwrap();
    let list = invoke(&main, "run_profile_list", r#"{"project":"1"}"#)
        .unwrap()
        .deserialize::<Vec<devdeck_core::profiles::RunProfile>>()
        .unwrap();
    assert_eq!(list[0].args, ["a b", ""]);
    let invalid_override =
        r#"{"project":"1","name":"Compile","environment":{"NOT=VALID":"synthetic-value"}}"#;
    let error = invoke(&main, "run_profile_start", invalid_override).unwrap_err();
    assert!(!error.contains("synthetic-value"));
    assert!(
        error.contains("Invalid environment variable name"),
        "{error}"
    );
    assert!(
        invoke(
            &main,
            "run_profile_delete",
            r#"{"project":"1","name":"Compile"}"#
        )
        .is_ok()
    );
    for command in [
        "run_profile_list",
        "run_profile_save",
        "run_profile_start",
        "run_profile_delete",
    ] {
        let error = invoke(&other, command, "{}").unwrap_err();
        assert!(error.contains("not allowed"), "{command}: {error}");
    }
    block_on(finish_shutdown(&app.state::<Core>())).unwrap();
}

#[test]
fn focus_ipc_is_main_only_and_routes_timer_history_and_statistics() {
    let database = Database::new();
    database.sql("conn.execute(\"INSERT INTO projects VALUES (1, '/tmp')\")");
    let app = database.host();
    let main = database.window(&app, "main");
    let other = database.window(&app, "other");
    for command in [
        "focus_status",
        "focus_start",
        "focus_change",
        "focus_history",
        "focus_statistics",
    ] {
        let error = invoke(&other, command, "{}").unwrap_err();
        assert!(error.contains("not allowed"), "{command}: {error}");
    }
    assert!(invoke(&main, "focus_status", "{}").is_ok());
    let error = invoke(&main, "focus_start", r#"{"minutes":181}"#).unwrap_err();
    assert!(error.contains("Choose 1 to 180 minutes"), "{error}");
    let error = invoke(&main, "focus_change", r#"{"id":"../1","action":"finish"}"#).unwrap_err();
    assert!(error.contains("Invalid focus session ID"), "{error}");

    invoke(&main, "focus_start", r#"{"minutes":25,"project":"1"}"#).unwrap();
    for action in ["pause", "resume", "finish", "finish"] {
        invoke(
            &main,
            "focus_change",
            &format!(r#"{{"id":"1","action":"{action}"}}"#),
        )
        .unwrap();
    }
    assert!(invoke(&main, "focus_history", r#"{"before":null}"#).is_ok());
    assert!(invoke(&main, "focus_statistics", "{}").is_ok());
    block_on(finish_shutdown(&app.state::<Core>())).unwrap();
}

#[test]
fn ai_cli_ipc_limits_launch_to_known_providers_and_the_main_window() {
    let database = Database::new();
    let app = database.host();
    let main = database.window(&app, "main");
    let other = database.window(&app, "other");
    let tools = invoke(&main, "ai_cli_discover", "{}")
        .unwrap()
        .deserialize::<Vec<std::collections::BTreeMap<String, String>>>()
        .unwrap();
    // Only Codex is discovered in v1; Antigravity is not in v1 (BL-070).
    assert_eq!(tools.len(), 1);
    for (tool, provider) in tools.iter().zip(["codex"]) {
        assert_eq!(tool["provider"], provider);
        assert!(matches!(
            tool["status"].as_str(),
            "available" | "incompatible" | "unavailable"
        ));
    }
    for (command, body) in [
        ("ai_cli_discover", "{}"),
        ("ai_cli_launch", r#"{"project":"1","provider":"codex"}"#),
    ] {
        let error = invoke(&other, command, body).unwrap_err();
        assert!(error.contains("not allowed"), "{error}");
    }
    let invalid = invoke(
        &main,
        "ai_cli_launch",
        r#"{"project":"1","provider":"/bin/sh"}"#,
    )
    .unwrap_err();
    assert!(invalid.contains("unknown variant"), "{invalid}");
    let error = invoke(
        &main,
        "ai_cli_launch",
        r#"{"project":"../escape","provider":"codex"}"#,
    )
    .unwrap_err();
    assert!(error.contains("Invalid project ID"), "{error}");
    block_on(finish_shutdown(&app.state::<Core>())).unwrap();
}

#[test]
fn headless_ipc_requires_local_window_and_prepared_approval() {
    let database = Database::new();
    let app = database.host();
    let main = database.window(&app, "main");
    let other = database.window(&app, "other");
    let approval = r#"{"token":"00000000-0000-4000-8000-000000000000","prompt":"Synthetic"}"#;
    for (command, body) in [
        ("headless_prepare", r#"{"project":"1","provider":"codex"}"#),
        ("headless_approve", approval),
        ("headless_cancel", r#"{"handle":"1"}"#),
        ("headless_attempts", r#"{"project":"1"}"#),
    ] {
        let denied = invoke(&other, command, body).unwrap_err();
        assert!(denied.contains("not allowed"), "{denied}");
    }
    let unprepared = invoke(&main, "headless_approve", approval).unwrap_err();
    assert!(
        unprepared.contains("Prepare a headless snapshot first"),
        "{unprepared}"
    );
    let malformed = invoke(
        &main,
        "headless_prepare",
        r#"{"project":"../escape","provider":"codex"}"#,
    )
    .unwrap_err();
    assert!(malformed.contains("Invalid project ID"), "{malformed}");
    block_on(finish_shutdown(&app.state::<Core>())).unwrap();
}

#[test]
fn patch_review_ipc_is_local_and_validates_identifiers_and_digests() {
    let database = Database::new();
    let app = database.host();
    let main = database.window(&app, "main");
    let other = database.window(&app, "other");
    let review = r#"{"project":"1","attempt":"1"}"#;
    let apply = r#"{"project":"1","attempt":"1","digest":"0000000000000000000000000000000000000000000000000000000000000000"}"#;
    for (command, body) in [("headless_patch", review), ("headless_patch_apply", apply)] {
        let denied = invoke(&other, command, body).unwrap_err();
        assert!(denied.contains("not allowed"), "{denied}");
    }
    let invalid_attempt = invoke(
        &main,
        "headless_patch",
        r#"{"project":"1","attempt":"../1"}"#,
    )
    .unwrap_err();
    assert!(
        invalid_attempt.contains("Invalid headless attempt ID"),
        "{invalid_attempt}"
    );
    let invalid_digest = invoke(
        &main,
        "headless_patch_apply",
        r#"{"project":"1","attempt":"1","digest":"not-a-digest"}"#,
    )
    .unwrap_err();
    assert!(
        invalid_digest.contains("Invalid reviewed diff digest"),
        "{invalid_digest}"
    );
    block_on(finish_shutdown(&app.state::<Core>())).unwrap();
}

#[test]
fn scheduler_ipc_validates_local_task_graph_and_has_no_apply_command() {
    let database = Database::new();
    database.sql("conn.execute(\"INSERT INTO projects (id, path) VALUES (1, '/fixture')\")");
    let app = database.host();
    let main = database.window(&app, "main");
    let other = database.window(&app, "other");
    let task = r#"{"project":"1","name":"build","dependencies":[]}"#;
    for (cmd, args) in [
        ("headless_task_save", task),
        ("headless_tasks", r#"{"project":"1"}"#),
        ("headless_task_cancel", r#"{"project":"1","task":"1"}"#),
    ] {
        let denied = invoke(&other, cmd, args).unwrap_err();
        assert!(denied.contains("not allowed"), "{denied}");
    }
    let id = invoke(&main, "headless_task_save", task)
        .unwrap()
        .deserialize::<String>()
        .unwrap();
    let invalid =
        format!(r#"{{"project":"1","task":"{id}","name":"cycle","dependencies":["{id}"]}}"#);
    assert!(
        invoke(&main, "headless_task_save", &invalid)
            .unwrap_err()
            .contains("depend on itself")
    );
    let listed = invoke(&main, "headless_tasks", r#"{"project":"1"}"#).unwrap();
    let tauri::ipc::InvokeResponseBody::Json(json) = listed else {
        panic!("Expected scheduled tasks as JSON");
    };
    assert!(json.contains(r#""name":"build""#), "{json}");
    assert!(json.contains(r#""ready":true"#), "{json}");
    assert!(invoke(&main, "headless_apply", r#"{"attempt":"1"}"#).is_err());
    let cancel = format!(r#"{{"project":"1","task":"{id}"}}"#);
    invoke(&main, "headless_task_cancel", &cancel).unwrap();
    block_on(finish_shutdown(&app.state::<Core>())).unwrap();
}

/// The commands registered in `with_commands`, read from the source so that a new command
/// cannot be added without this test covering it.
fn registered_commands() -> Vec<String> {
    let source = include_str!("main.rs");
    let start = source
        .find("tauri::generate_handler![")
        .expect("generate_handler! not found");
    let body = &source[start + "tauri::generate_handler![".len()..];
    let body = &body[..body.find(']').expect("unterminated generate_handler!")];
    body.split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect()
}

#[test]
fn every_registered_command_is_denied_outside_the_main_window() {
    // TASK-025 A4: capabilities are scoped to the main window for every command.
    let commands = registered_commands();
    assert!(
        commands.len() >= 30,
        "parsed too few commands: {commands:?}"
    );
    let database = Database::new();
    let app = database.host();
    let other = database.window(&app, "other");
    for command in &commands {
        let error = invoke(&other, command, "{}").unwrap_err();
        assert!(error.contains("not allowed"), "{command}: {error}");
    }
    block_on(finish_shutdown(&app.state::<Core>())).unwrap();
}

/// BL-049 follow-up: a command parked while holding its app handle must not keep shutdown
/// waiting past the bound, and shutdown reports the skipped reconciliation.
#[test]
fn shutdown_gives_up_on_a_parked_handler_within_the_bound() {
    let database = Database::new();
    let app = database.host();
    let handle = app.handle().clone();
    // Stands in for a handler blocked on a filesystem probe on a dead mount.
    let parked = block_on(active_app(&handle.state::<Core>())).unwrap();
    let (done, finished) = std::sync::mpsc::channel();
    let shutdown = spawn(async move {
        let result = finish_shutdown(&handle.state::<Core>()).await;
        let _ = done.send(());
        result
    });
    let started = std::time::Instant::now();
    finished
        .recv_timeout(Duration::from_secs(15))
        .expect("shutdown waited past its bound for a parked handler");
    assert!(started.elapsed() < Duration::from_secs(10));
    let error = block_on(shutdown).unwrap().unwrap_err();
    assert!(format!("{error:#}").contains("skipped SQLite reconciliation"));
    drop(parked);
}
