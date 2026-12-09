use devdeck_core::{
    App,
    ai_cli::{AiCli, AiProvider},
    focus::{FocusAction, FocusRecord, FocusStatus, FocusTotal},
    headless::{Approval, Attempt, PatchView, Task},
    profiles::RunProfile,
};
use devdeck_terminal::{Launch, Session};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tauri::{Manager, RunEvent, Runtime, State, async_runtime::RwLock, ipc::Response};
use tracing_subscriber::fmt::writer::BoxMakeWriter;

type CommandResult<T> = Result<T, String>;
type Core = RwLock<Option<Arc<App>>>;

fn active_core(core: &Option<Arc<App>>) -> CommandResult<&App> {
    core.as_deref()
        .ok_or_else(|| "DevDeck is shutting down".into())
}

/// Returns an owned handle and releases the core lock before the caller awaits. Probes
/// that touch the filesystem must not hold the shared lock, which shutdown needs for write.
async fn active_app<T>(core: &RwLock<Option<Arc<T>>>) -> CommandResult<Arc<T>> {
    core.read()
        .await
        .clone()
        .ok_or_else(|| "DevDeck is shutting down".into())
}

fn readable(error: anyhow::Error) -> String {
    format!("{error:#}")
}

#[tauri::command]
async fn terminal_list(core: State<'_, Core>) -> CommandResult<Vec<Session>> {
    let core = core.read().await;
    Ok(active_core(&core)?.engine().list())
}

#[tauri::command]
async fn media_now_playing(
    core: State<'_, Core>,
) -> CommandResult<devdeck_core::media::NowPlaying> {
    let core = core.read().await;
    Ok(active_core(&core)?.now_playing())
}

fn desktop_shell() -> PathBuf {
    std::env::var_os("SHELL")
        .map(PathBuf::from)
        .filter(|shell| shell.is_absolute() && shell.is_file())
        .unwrap_or_else(|| "/bin/bash".into())
}

#[tauri::command]
async fn focus_status(core: State<'_, Core>) -> CommandResult<FocusStatus> {
    active_app(&core)
        .await?
        .focus_status()
        .await
        .map_err(readable)
}

#[tauri::command]
async fn focus_start(
    core: State<'_, Core>,
    minutes: u16,
    project: Option<String>,
) -> CommandResult<FocusStatus> {
    active_app(&core)
        .await?
        .start_focus(minutes, project.as_deref())
        .await
        .map_err(readable)
}

#[tauri::command]
async fn focus_change(
    core: State<'_, Core>,
    id: String,
    action: FocusAction,
) -> CommandResult<FocusStatus> {
    active_app(&core)
        .await?
        .change_focus(&id, action)
        .await
        .map_err(readable)
}

#[tauri::command]
async fn focus_history(
    core: State<'_, Core>,
    before: Option<String>,
) -> CommandResult<Vec<FocusRecord>> {
    active_app(&core)
        .await?
        .focus_history(before.as_deref())
        .await
        .map_err(readable)
}

#[tauri::command]
async fn focus_statistics(core: State<'_, Core>) -> CommandResult<Vec<FocusTotal>> {
    active_app(&core)
        .await?
        .focus_statistics()
        .await
        .map_err(readable)
}

#[tauri::command]
async fn project_list(
    core: State<'_, Core>,
) -> CommandResult<Vec<devdeck_core::projects::Project>> {
    active_app(&core).await?.projects().await.map_err(readable)
}

#[tauri::command]
async fn project_register(
    core: State<'_, Core>,
    path: String,
) -> CommandResult<devdeck_core::projects::Project> {
    active_app(&core)
        .await?
        .register_project(&path)
        .await
        .map_err(readable)
}

#[tauri::command]
async fn project_discover(
    core: State<'_, Core>,
    root: String,
) -> CommandResult<devdeck_core::projects::Discovery> {
    active_app(&core)
        .await?
        .discover_projects(&root)
        .await
        .map_err(readable)
}

#[tauri::command]
async fn project_git_status(
    core: State<'_, Core>,
    id: String,
) -> CommandResult<devdeck_core::git::GitInspection> {
    active_app(&core)
        .await?
        .project_git_status(&id)
        .await
        .map_err(readable)
}

#[tauri::command]
async fn project_launch(core: State<'_, Core>, id: String) -> CommandResult<Session> {
    active_app(&core)
        .await?
        .launch_project(&id, desktop_shell())
        .await
        .map_err(readable)
}

#[tauri::command]
async fn ai_cli_discover(core: State<'_, Core>) -> CommandResult<Vec<AiCli>> {
    active_app(&core)
        .await?
        .discover_ai_clis()
        .await
        .map_err(readable)
}

#[tauri::command]
async fn ai_cli_launch(
    core: State<'_, Core>,
    project: String,
    provider: AiProvider,
) -> CommandResult<Session> {
    active_app(&core)
        .await?
        .launch_ai_cli(&project, provider)
        .await
        .map_err(readable)
}

#[tauri::command]
async fn headless_prepare(
    core: State<'_, Core>,
    project: String,
    provider: AiProvider,
    task: Option<String>,
) -> CommandResult<Approval> {
    let app = active_app(&core).await?;
    match task {
        Some(task) => app.prepare_headless_task(&project, &task, provider).await,
        None => app.prepare_headless(&project, provider).await,
    }
    .map_err(readable)
}

#[tauri::command]
async fn headless_approve(
    core: State<'_, Core>,
    token: String,
    prompt: String,
) -> CommandResult<String> {
    active_app(&core)
        .await?
        .approve_headless(&token, prompt)
        .await
        .map_err(readable)
}

#[tauri::command]
async fn headless_cancel(core: State<'_, Core>, handle: String) -> CommandResult<()> {
    active_app(&core)
        .await?
        .cancel_headless(&handle)
        .await
        .map_err(readable)
}

#[tauri::command]
async fn headless_attempts(core: State<'_, Core>, project: String) -> CommandResult<Vec<Attempt>> {
    active_app(&core)
        .await?
        .headless_attempts(&project)
        .await
        .map_err(readable)
}

#[tauri::command]
async fn headless_tasks(core: State<'_, Core>, project: String) -> CommandResult<Vec<Task>> {
    active_app(&core)
        .await?
        .headless_tasks(&project)
        .await
        .map_err(readable)
}

#[tauri::command]
async fn headless_task_save(
    core: State<'_, Core>,
    project: String,
    task: Option<String>,
    name: String,
    dependencies: Vec<String>,
) -> CommandResult<String> {
    active_app(&core)
        .await?
        .save_headless_task(&project, task.as_deref(), &name, dependencies)
        .await
        .map_err(readable)
}

#[tauri::command]
async fn headless_task_cancel(
    core: State<'_, Core>,
    project: String,
    task: String,
) -> CommandResult<()> {
    active_app(&core)
        .await?
        .cancel_headless_task(&project, &task)
        .await
        .map_err(readable)
}

#[tauri::command]
async fn headless_patch(
    core: State<'_, Core>,
    project: String,
    attempt: String,
) -> CommandResult<PatchView> {
    active_app(&core)
        .await?
        .headless_patch(&project, &attempt)
        .await
        .map_err(readable)
}

#[tauri::command]
async fn headless_patch_apply(
    core: State<'_, Core>,
    project: String,
    attempt: String,
    digest: String,
) -> CommandResult<()> {
    active_app(&core)
        .await?
        .apply_headless_patch(&project, &attempt, &digest)
        .await
        .map_err(readable)
}

#[tauri::command]
async fn run_profile_list(
    core: State<'_, Core>,
    project: String,
) -> CommandResult<Vec<RunProfile>> {
    active_app(&core)
        .await?
        .run_profiles(&project)
        .await
        .map_err(readable)
}

#[tauri::command]
async fn run_profile_save(
    core: State<'_, Core>,
    project: String,
    profile: RunProfile,
) -> CommandResult<()> {
    active_app(&core)
        .await?
        .save_run_profile(&project, profile)
        .await
        .map_err(readable)
}

#[tauri::command]
async fn run_profile_delete(
    core: State<'_, Core>,
    project: String,
    name: String,
) -> CommandResult<()> {
    active_app(&core)
        .await?
        .delete_run_profile(&project, &name)
        .await
        .map_err(readable)
}

#[tauri::command]
async fn run_profile_start(
    core: State<'_, Core>,
    project: String,
    name: String,
    environment: BTreeMap<String, String>,
) -> CommandResult<Session> {
    active_app(&core)
        .await?
        .run_profile(&project, &name, environment)
        .await
        .map_err(readable)
}

#[tauri::command]
async fn terminal_create(
    core: State<'_, Core>,
    name: String,
    cwd: Option<PathBuf>,
) -> CommandResult<Session> {
    let cwd = cwd
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
        .ok_or_else(|| "Enter a working directory".to_string())?;
    active_app(&core)
        .await?
        .launch(&name, Launch::shell(cwd, desktop_shell()))
        .await
        .map_err(readable)
}

#[tauri::command]
async fn terminal_restart(core: State<'_, Core>, id: String) -> CommandResult<Session> {
    let app = active_app(&core).await?;
    let previous = app.engine().session(&id).map_err(readable)?;
    if !previous.state.finished() {
        return Err("Close the running terminal before restarting it".into());
    }
    app.launch(&previous.name, previous.launch)
        .await
        .map_err(readable)
}

#[tauri::command]
async fn terminal_rename(core: State<'_, Core>, id: String, name: String) -> CommandResult<()> {
    let app = active_app(&core).await?;
    app.rename(&id, &name).await.map_err(readable)
}

#[tauri::command]
async fn terminal_history(
    core: State<'_, Core>,
    after: Option<Session>,
) -> CommandResult<Vec<Session>> {
    let app = active_app(&core).await?;
    app.history_page(after.as_ref()).await.map_err(readable)
}

#[tauri::command]
async fn terminal_stop(core: State<'_, Core>, id: String) -> CommandResult<()> {
    let app = active_app(&core).await?;
    app.engine().stop(&id).await.map_err(readable)
}

#[tauri::command]
async fn terminal_input(core: State<'_, Core>, id: String, bytes: Vec<u8>) -> CommandResult<()> {
    let app = active_app(&core).await?;
    app.engine().input(&id, bytes).await.map_err(readable)
}

#[tauri::command]
async fn terminal_resize(
    core: State<'_, Core>,
    id: String,
    cols: u16,
    rows: u16,
) -> CommandResult<()> {
    let app = active_app(&core).await?;
    app.engine().resize(&id, cols, rows).await.map_err(readable)
}

#[tauri::command]
async fn terminal_read(core: State<'_, Core>, id: String, offset: u64) -> CommandResult<Response> {
    let output = active_app(&core)
        .await?
        .engine()
        .read(&id, offset)
        .await
        .map_err(readable)?;
    Ok(Response::new(read_frame(
        output.offset,
        output.finished,
        &output.bytes,
    )))
}

fn read_frame(offset: u64, finished: bool, bytes: &[u8]) -> Vec<u8> {
    let mut frame = Vec::with_capacity(9 + bytes.len());
    frame.extend(offset.to_le_bytes());
    frame.push(u8::from(finished));
    frame.extend(bytes);
    frame
}

struct Exiting(AtomicBool);

fn with_commands<R: Runtime>(builder: tauri::Builder<R>) -> tauri::Builder<R> {
    builder.invoke_handler(tauri::generate_handler![
        terminal_list,
        terminal_create,
        terminal_restart,
        terminal_rename,
        terminal_history,
        terminal_stop,
        terminal_input,
        terminal_resize,
        terminal_read,
        media_now_playing,
        project_list,
        project_register,
        project_discover,
        project_git_status,
        project_launch,
        ai_cli_discover,
        ai_cli_launch,
        headless_prepare,
        headless_approve,
        headless_cancel,
        headless_attempts,
        headless_tasks,
        headless_task_save,
        headless_task_cancel,
        headless_patch,
        headless_patch_apply,
        run_profile_list,
        run_profile_save,
        run_profile_delete,
        run_profile_start,
        focus_status,
        focus_start,
        focus_change,
        focus_history,
        focus_statistics,
    ])
}

/// How long shutdown waits for in-flight commands to release their app handles. A
/// filesystem probe on a dead mount must not hold shutdown forever.
const HANDLE_WAIT: Duration = Duration::from_secs(5);

/// Removes the app once in-flight commands drop their handles, or fails after `wait`.
/// On failure the app is not reconciled here; its actor still drains queued writes
/// when the last handle is dropped, and the next start recovers any open sessions.
async fn take_app_within(core: &Core, wait: Duration) -> anyhow::Result<Option<App>> {
    let Some(mut app) = core.write().await.take() else {
        return Ok(None);
    };
    let deadline = std::time::Instant::now() + wait;
    loop {
        match Arc::try_unwrap(app) {
            Ok(app) => return Ok(Some(app)),
            Err(shared) if std::time::Instant::now() >= deadline => {
                anyhow::bail!(
                    "{} command(s) still hold DevDeck after {}s; skipped SQLite reconciliation",
                    Arc::strong_count(&shared) - 1,
                    wait.as_secs()
                );
            }
            Err(shared) => app = shared,
        }
        // Poll off the async executor; a handle settles when its blocking work returns.
        let _ = tauri::async_runtime::spawn_blocking(|| {
            std::thread::sleep(Duration::from_millis(10));
        })
        .await;
    }
}

async fn finish_shutdown(core: &Core) -> anyhow::Result<()> {
    // Keep the shared lock during shutdown so admitted calls can settle while
    // App stops accepting launches and signals the supervisors.
    let shutdown = match core.read().await.as_ref() {
        Some(app) => app.shutdown().await,
        None => return Ok(()),
    };
    tracing::debug!(?shutdown, "DevDeck bounded shutdown returned");
    // Take ownership after the remaining IPC calls release their handles.
    // App::close waits for SQLite even if the bounded shutdown phase timed out.
    let reconciliation = match take_app_within(core, HANDLE_WAIT).await {
        Ok(Some(app)) => app.close().await,
        Ok(None) => Ok(()),
        Err(error) => Err(error),
    };
    if let Err(error) = &reconciliation {
        tracing::error!(%error, "Reconcile DevDeck persistence before exit");
    }
    shutdown.and(reconciliation)
}

/// How long exit waits for queued log lines to reach stderr.
const LOG_FLUSH: Duration = Duration::from_millis(500);

fn main() {
    devdeck_terminal::run_profile_exec_if_requested();
    // BL-006: log lines go through a bounded queue to a writer thread, so a stalled
    // stderr drops lines instead of blocking an executor thread.
    let logs = log_sink::NonBlocking::spawn(std::io::stderr(), log_sink::CAPACITY).ok();
    let writer = match logs.clone() {
        Some(logs) => BoxMakeWriter::new(logs),
        None => BoxMakeWriter::new(std::io::stderr),
    };
    let flush_logs = move || {
        if let Some(logs) = &logs {
            logs.flush(LOG_FLUSH);
        }
    };
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "warn,devdeck_terminal=info,devdeck_core=info".into()),
        )
        .with_writer(writer)
        .init();
    let application = with_commands(tauri::Builder::default())
        .manage(Exiting(AtomicBool::new(false)))
        .setup(|app| {
            let path = app.path().app_local_data_dir()?;
            let core = tauri::async_runtime::block_on(App::open(&path))?;
            app.manage(Core::new(Some(Arc::new(core))));
            Ok(())
        })
        .build(tauri::generate_context!());
    let application = match application {
        Ok(app) => app,
        Err(error) => {
            tracing::error!(%error, "Start DevDeck");
            flush_logs();
            std::process::exit(1);
        }
    };
    application.run(move |app, event| {
        if let RunEvent::ExitRequested {
            api, code: None, ..
        } = event
        {
            api.prevent_exit();
            if !app.state::<Exiting>().0.swap(true, Ordering::AcqRel) {
                let app = app.clone();
                let flush_logs = flush_logs.clone();
                tauri::async_runtime::spawn(async move {
                    let code = match finish_shutdown(&app.state::<Core>()).await {
                        Ok(()) => 0,
                        Err(error) => {
                            tracing::error!(%error, "Finish DevDeck shutdown");
                            1
                        }
                    };
                    tauri::async_runtime::spawn_blocking(flush_logs).await.ok();
                    app.exit(code);
                });
            }
        }
    });
}

mod log_sink;

#[cfg(test)]
mod tests {
    use super::{active_app, read_frame};
    use std::sync::Arc;
    use tauri::async_runtime::RwLock;

    /// BL-049: a probe command keeps an owned handle, not the core lock, while it awaits.
    #[test]
    fn active_app_releases_the_core_lock_before_the_caller_awaits() {
        tauri::async_runtime::block_on(async {
            let core = RwLock::new(Some(Arc::new(7u32)));
            let app = active_app(&core).await.unwrap();
            assert!(
                core.try_write().is_ok(),
                "a filesystem probe must not hold the core lock"
            );
            assert_eq!(*app, 7);
        });
    }

    #[test]
    fn read_response_uses_little_endian_offset_finished_flag_and_raw_bytes() {
        let frame = read_frame(0x0102_0304_0506_0708, true, &[0, 0xff, 0xc3]);
        assert_eq!(&frame[..8], &0x0102_0304_0506_0708u64.to_le_bytes());
        assert_eq!(frame[8], 1);
        assert_eq!(&frame[9..], &[0, 0xff, 0xc3]);
        assert_eq!(read_frame(0, false, &[]), [0; 9]);
    }
}

#[cfg(test)]
mod ipc_tests;
