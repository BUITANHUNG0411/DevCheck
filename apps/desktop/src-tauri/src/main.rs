use devdeck_core::App;
use devdeck_terminal::{Launch, Session};
use std::{
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
};
use tauri::{Manager, RunEvent, State, ipc::Response};

type CommandResult<T> = Result<T, String>;

fn readable(error: anyhow::Error) -> String {
    format!("{error:#}")
}

#[tauri::command]
fn terminal_list(app: State<'_, App>) -> Vec<Session> {
    app.engine().list()
}

#[tauri::command]
fn media_now_playing(app: State<'_, App>) -> devdeck_core::media::NowPlaying {
    app.now_playing()
}

#[tauri::command]
async fn terminal_create(
    app: State<'_, App>,
    name: String,
    cwd: Option<PathBuf>,
) -> CommandResult<Session> {
    let shell = std::env::var_os("SHELL")
        .map(PathBuf::from)
        .filter(|shell| shell.is_absolute() && shell.is_file())
        .unwrap_or_else(|| "/bin/bash".into());
    let cwd = cwd
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
        .ok_or_else(|| "Enter a working directory".to_string())?;
    app.launch(&name, Launch::shell(cwd, shell))
        .await
        .map_err(readable)
}

#[tauri::command]
async fn terminal_restart(app: State<'_, App>, id: String) -> CommandResult<Session> {
    let previous = app.engine().session(&id).map_err(readable)?;
    if !previous.state.finished() {
        return Err("Close the running terminal before restarting it".into());
    }
    app.launch(&previous.name, previous.launch)
        .await
        .map_err(readable)
}

#[tauri::command]
fn terminal_rename(app: State<'_, App>, id: String, name: String) -> CommandResult<()> {
    app.engine().rename(&id, &name).map_err(readable)
}

#[tauri::command]
async fn terminal_stop(app: State<'_, App>, id: String) -> CommandResult<()> {
    app.engine().stop(&id).await.map_err(readable)
}

#[tauri::command]
async fn terminal_input(app: State<'_, App>, id: String, bytes: Vec<u8>) -> CommandResult<()> {
    app.engine().input(&id, bytes).await.map_err(readable)
}

#[tauri::command]
async fn terminal_resize(
    app: State<'_, App>,
    id: String,
    cols: u16,
    rows: u16,
) -> CommandResult<()> {
    app.engine().resize(&id, cols, rows).await.map_err(readable)
}

#[tauri::command]
async fn terminal_read(app: State<'_, App>, id: String, offset: u64) -> CommandResult<Response> {
    let output = app.engine().read(&id, offset).await.map_err(readable)?;
    let mut frame = Vec::with_capacity(9 + output.bytes.len());
    frame.extend(output.offset.to_le_bytes());
    frame.push(u8::from(output.finished));
    frame.extend(output.bytes);
    Ok(Response::new(frame))
}

struct Exiting(AtomicBool);

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "warn,devdeck_terminal=info,devdeck_core=info".into()),
        )
        .with_writer(std::io::stderr)
        .init();
    let application = tauri::Builder::default()
        .manage(Exiting(AtomicBool::new(false)))
        .setup(|app| {
            let path = app.path().app_local_data_dir()?;
            let core = tauri::async_runtime::block_on(App::open(&path))?;
            app.manage(core);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            terminal_list,
            terminal_create,
            terminal_restart,
            terminal_rename,
            terminal_stop,
            terminal_input,
            terminal_resize,
            terminal_read,
            media_now_playing
        ])
        .build(tauri::generate_context!());
    let application = match application {
        Ok(app) => app,
        Err(error) => {
            tracing::error!(%error, "Start DevDeck");
            std::process::exit(1);
        }
    };
    application.run(|app, event| {
        if let RunEvent::ExitRequested {
            api, code: None, ..
        } = event
        {
            api.prevent_exit();
            if !app.state::<Exiting>().0.swap(true, Ordering::AcqRel) {
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    if let Err(error) = app.state::<App>().shutdown().await {
                        tracing::error!(%error, "Finish DevDeck shutdown");
                    }
                    app.exit(0);
                });
            }
        }
    });
}
