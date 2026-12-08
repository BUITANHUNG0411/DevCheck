use anyhow::{Context, Result, ensure};
use devdeck_persistence::Store;
use devdeck_terminal::{Engine, Launch, Session};
use std::{
    fs::{File, OpenOptions},
    path::Path,
    time::Duration,
};
use tokio::{sync::Mutex, task::JoinHandle};

pub struct App {
    engine: Engine,
    store: Store,
    updates: Mutex<Option<JoinHandle<()>>>,
    _ownership: File,
}

impl App {
    pub async fn open(data: &Path) -> Result<Self> {
        std::fs::create_dir_all(data).context("Create DevDeck data directory")?;
        let ownership = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(data.join("instance.lock"))?;
        ownership
            .try_lock()
            .context("DevDeck already owns this data directory")?;
        let store = Store::open(&data.join("devdeck.sqlite")).await?;
        let (engine, mut changes) = Engine::new(store.recover().await?);
        let db = store.clone();
        let updates = tokio::spawn(async move {
            while let Some(session) = changes.recv().await {
                if let Err(error) = db.save(&session).await {
                    tracing::error!(%error, id = %session.id, "Save terminal lifecycle");
                }
            }
        });
        Ok(Self {
            engine,
            store,
            updates: Mutex::new(Some(updates)),
            _ownership: ownership,
        })
    }

    pub fn engine(&self) -> &Engine {
        &self.engine
    }

    pub async fn launch(&self, name: &str, launch: Launch) -> Result<Session> {
        let lifecycle = self.updates.lock().await;
        ensure!(lifecycle.is_some(), "DevDeck is shutting down");
        let session = self.engine.register(name, launch)?;
        if let Err(error) = self.store.save(&session).await {
            self.engine.fail_registration(&session.id)?;
            return Err(error).context("Save new terminal");
        }
        self.engine.start(&session.id)?;
        self.engine.session(&session.id)
    }

    pub async fn shutdown(&self) -> Result<()> {
        let mut lifecycle = self.updates.lock().await;
        for session in self
            .engine
            .list()
            .into_iter()
            .filter(|session| !session.state.finished())
        {
            if let Err(error) = self.engine.stop(&session.id).await {
                tracing::warn!(%error, id = %session.id, "Close terminal during shutdown");
            }
        }
        let settled = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if self
                    .engine
                    .list()
                    .iter()
                    .all(|session| session.state.finished())
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await;
        if let Some(task) = lifecycle.take() {
            task.abort();
            let _ = task.await;
        }
        self.store.save_all(&self.engine.list()).await?;
        settled.context("Some terminal sessions could not be stopped during shutdown")?;
        Ok(())
    }
}

impl Drop for App {
    fn drop(&mut self) {
        if let Some(task) = self.updates.get_mut().take() {
            task.abort();
        }
    }
}
