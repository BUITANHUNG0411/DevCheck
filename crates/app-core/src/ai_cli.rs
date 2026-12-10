use crate::App;
use anyhow::{Context, Result, bail};
use devdeck_terminal::{Launch, Session, SessionKind, has_effective_execute_access};
use serde::{Deserialize, Serialize};
use std::{env, fs, path::PathBuf};

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AiProvider {
    Codex,
    Antigravity,
}

impl AiProvider {
    fn executable(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Antigravity => "agy",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Antigravity => "Antigravity",
        }
    }
}

#[derive(Debug, Serialize)]
pub struct AiCli {
    provider: AiProvider,
    #[serde(flatten)]
    installation: Installation,
    #[serde(rename = "pathWarning", skip_serializing_if = "Option::is_none")]
    path_warning: Option<&'static str>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub(crate) enum Installation {
    Available { executable: PathBuf },
    Unavailable,
    Incompatible,
}

pub(crate) struct SearchPath {
    directories: Vec<PathBuf>,
    path_warning: Option<&'static str>,
}

impl SearchPath {
    fn new(path: Option<std::ffi::OsString>, home: Option<PathBuf>) -> Self {
        let mut directories = Vec::new();
        let mut path_warning = None;
        for directory in path.as_deref().into_iter().flat_map(env::split_paths) {
            if directory.is_absolute() {
                directories.push(directory);
            } else {
                path_warning = Some("Relative PATH entries were ignored.");
            }
        }
        if let Some(home) = home.filter(|home| home.is_absolute()) {
            directories.extend([".local/bin", "bin", ".npm-global/bin"].map(|dir| home.join(dir)));
        }
        directories.extend(["/usr/local/bin", "/usr/bin"].map(PathBuf::from));
        Self {
            directories,
            path_warning,
        }
    }

    pub(crate) fn from_environment() -> Self {
        Self::new(env::var_os("PATH"), env::var_os("HOME").map(PathBuf::from))
    }

    pub(crate) fn find(&self, provider: AiProvider) -> Installation {
        let mut status = Installation::Unavailable;
        for directory in &self.directories {
            let candidate = directory.join(provider.executable());
            match fs::symlink_metadata(&candidate) {
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => {
                    status = Installation::Incompatible;
                    continue;
                }
            }
            status = Installation::Incompatible;
            let Ok(executable) = candidate.canonicalize() else {
                continue;
            };
            let Ok(metadata) = executable.metadata() else {
                continue;
            };
            if metadata.is_file()
                && has_effective_execute_access(&executable)
                && executable.to_str().is_some()
            {
                return Installation::Available { executable };
            }
        }
        status
    }
}

/// Providers offered for discovery in v1. Antigravity (AGY) is not in v1 (BL-070):
/// it is not offered, though its existing search and launch code is kept.
pub(crate) const DISCOVERED_PROVIDERS: [AiProvider; 1] = [AiProvider::Codex];

impl App {
    pub async fn discover_ai_clis(&self) -> Result<Vec<AiCli>> {
        tokio::task::spawn_blocking(|| {
            let search = SearchPath::from_environment();
            DISCOVERED_PROVIDERS
                .into_iter()
                .map(|provider| AiCli {
                    provider,
                    installation: search.find(provider),
                    path_warning: search.path_warning,
                })
                .collect()
        })
        .await
        .context("Discover AI CLIs")
    }

    pub async fn launch_ai_cli(&self, project: &str, provider: AiProvider) -> Result<Session> {
        self.launch_ai_cli_from(project, provider, SearchPath::from_environment())
            .await
    }

    async fn launch_ai_cli_from(
        &self,
        project: &str,
        provider: AiProvider,
        search: SearchPath,
    ) -> Result<Session> {
        let cwd = self.project_directory(project).await?;
        let installation = tokio::task::spawn_blocking(move || search.find(provider))
            .await
            .context("Locate AI CLI")?;
        let executable = match installation {
            Installation::Available { executable } => executable,
            Installation::Unavailable => bail!("{} is unavailable", provider.name()),
            Installation::Incompatible => bail!("{} has no usable executable", provider.name()),
        };

        self.launch_session(
            provider.name(),
            Launch {
                executable,
                args: vec![],
                cwd,
                kind: SessionKind::InteractiveAi,
                project_id: Some(project.into()),
                agent_id: None,
            },
            Default::default(),
        )
        .await
    }
}

#[cfg(test)]
mod tests;
