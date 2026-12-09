use crate::{App, projects::revalidate};
use anyhow::{Context, Result, ensure};
use devdeck_persistence::RunProfileRecord;
use devdeck_terminal::{Launch, RunEnvironment, Session, SessionKind};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Component, Path},
};

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct RunProfile {
    pub name: String,
    pub executable: String,
    pub args: Vec<String>,
    /// A relative path from the registered project root. Empty means the root.
    pub directory: String,
}

impl From<RunProfileRecord> for RunProfile {
    fn from(record: RunProfileRecord) -> Self {
        Self {
            name: record.name,
            executable: record.executable,
            args: record.args,
            directory: record.directory,
        }
    }
}

fn validate_name(name: &str) -> Result<()> {
    ensure!(
        !name.is_empty()
            && name == name.trim()
            && name.chars().count() <= 80
            && !name.chars().any(char::is_control),
        "Use a profile name of 1–80 printable characters without surrounding whitespace"
    );
    Ok(())
}

impl RunProfile {
    fn validate(&self) -> Result<()> {
        validate_name(&self.name)?;
        ensure!(
            self.executable.len() <= 4095
                && !self.executable.contains('\0')
                && Path::new(&self.executable).is_absolute(),
            "Enter an absolute executable path"
        );
        ensure!(
            self.args.len() <= 256
                && self
                    .args
                    .iter()
                    .all(|arg| arg.len() <= 16 * 1024 && !arg.contains('\0'))
                && self.args.iter().map(String::len).sum::<usize>() <= 64 * 1024,
            "Use up to 256 arguments totaling at most 64 KiB, without NUL bytes"
        );
        ensure!(
            self.directory.len() <= 4095
                && !self.directory.contains('\0')
                && Path::new(&self.directory)
                    .components()
                    .all(|part| { matches!(part, Component::Normal(_) | Component::CurDir) }),
            "Working directory must stay inside the project"
        );
        Ok(())
    }
}

impl App {
    pub async fn run_profiles(&self, project: &str) -> Result<Vec<RunProfile>> {
        let project = self.registered_project(project).await?;
        Ok(self
            .store
            .run_profiles(project.id)
            .await?
            .into_iter()
            .map(RunProfile::from)
            .collect())
    }

    pub async fn save_run_profile(&self, project: &str, profile: RunProfile) -> Result<()> {
        profile.validate()?;
        let project = self.registered_project(project).await?;
        self.store
            .save_run_profile(
                project.id,
                RunProfileRecord {
                    name: profile.name,
                    executable: profile.executable,
                    args: profile.args,
                    directory: profile.directory,
                },
            )
            .await
    }

    pub async fn delete_run_profile(&self, project: &str, name: &str) -> Result<()> {
        validate_name(name)?;
        let project = self.registered_project(project).await?;
        self.store.delete_run_profile(project.id, name).await
    }

    pub async fn run_profile(
        &self,
        project: &str,
        name: &str,
        environment: BTreeMap<String, String>,
    ) -> Result<Session> {
        validate_name(name)?;
        let environment = RunEnvironment::new(environment)?;
        let record = self.registered_project(project).await?;
        let profile = RunProfile::from(
            self.store
                .run_profile(record.id, name)
                .await?
                .context("Unknown run profile")?,
        );
        profile.validate()?;
        let directory = profile.directory;
        let cwd = tokio::task::spawn_blocking(move || {
            let mut cwd = revalidate(&record.path)?;
            // Build the absolute path without dot segments. The engine rejects
            // symlinks during canonicalization and reopens it securely at spawn.
            cwd.extend(
                Path::new(&directory)
                    .components()
                    .filter_map(|part| match part {
                        Component::Normal(name) => Some(name),
                        _ => None,
                    }),
            );
            Ok::<_, anyhow::Error>(cwd)
        })
        .await
        .context("Check profile working directory")??;
        self.launch_session(
            &profile.name,
            Launch {
                executable: profile.executable.into(),
                args: profile.args,
                cwd,
                kind: SessionKind::Run,
                project_id: Some(project.into()),
                agent_id: None,
            },
            environment,
        )
        .await
    }
}
