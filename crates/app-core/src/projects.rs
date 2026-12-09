use crate::App;
use anyhow::{Context, Result, ensure};
use devdeck_persistence::ProjectRecord;
use devdeck_terminal::{
    Launch, Session,
    directory::{
        descriptor_path, is_proc_or_sysfs, is_same_mount_directory, open_canonical_directory,
    },
};
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsStr,
    fs, io,
    path::{Component, Path, PathBuf},
};

const MAX_PATH_BYTES: usize = 4095;
const DISCOVERY_ENTRY_LIMIT: usize = 1024;

#[derive(Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct Project {
    pub id: String,
    pub path: String,
    pub available: bool,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Discovery {
    pub paths: Vec<String>,
    pub truncated: bool,
}

impl From<ProjectRecord> for Project {
    fn from(record: ProjectRecord) -> Self {
        let available = revalidate(&record.path).is_ok();
        Self {
            id: record.id.to_string(),
            path: record.path,
            available,
        }
    }
}

impl App {
    pub async fn register_project(&self, path: &str) -> Result<Project> {
        let path = validate_path(path)?.to_owned();
        let canonical = tokio::task::spawn_blocking(move || canonical_directory(&path))
            .await
            .context("Check project path")??;
        let record = self.store.register_project(&canonical).await?;
        tokio::task::spawn_blocking(move || record.into())
            .await
            .context("Check registered project")
    }

    pub async fn projects(&self) -> Result<Vec<Project>> {
        let records = self.store.projects().await?;
        tokio::task::spawn_blocking(move || records.into_iter().map(Project::from).collect())
            .await
            .context("Check registered projects")
    }

    pub async fn discover_projects(&self, root: &str) -> Result<Discovery> {
        let root = validate_path(root)?.to_owned();
        tokio::task::spawn_blocking(move || discover(&root, is_same_mount_directory))
            .await
            .context("Discover projects")?
    }

    pub async fn launch_project(&self, id: &str, shell: PathBuf) -> Result<Session> {
        let mut launch = Launch::shell(PathBuf::new(), shell);
        launch.project_id = Some(id.to_owned());
        self.launch("Project shell", launch).await
    }

    pub(super) async fn project_directory(&self, id: &str) -> Result<PathBuf> {
        let project = self.registered_project(id).await?;
        tokio::task::spawn_blocking(move || revalidate(&project.path))
            .await
            .context("Check project directory")?
    }

    pub(super) async fn registered_project(&self, id: &str) -> Result<ProjectRecord> {
        ensure!(
            !id.is_empty() && id.len() <= 19 && id.bytes().all(|byte| byte.is_ascii_digit()),
            "Invalid project ID"
        );
        let key: i64 = id.parse().context("Invalid project ID")?;
        ensure!(key > 0 && !id.starts_with('0'), "Invalid project ID");
        self.store.project(key).await?.context("Unknown project")
    }
}

fn validate_path(path: &str) -> Result<&Path> {
    ensure!(
        path.len() <= MAX_PATH_BYTES && !path.contains('\0'),
        "Invalid project path"
    );
    let path = Path::new(path);
    ensure!(path.is_absolute(), "Enter an absolute directory path");
    Ok(path)
}

fn canonical_directory(path: &Path) -> Result<String> {
    let path = path.canonicalize().context("Open directory path")?;
    ensure!(path.is_dir(), "Project path must be a directory");
    let path = path
        .into_os_string()
        .into_string()
        .map_err(|_| anyhow::anyhow!("Project directory path must be UTF-8"))?;
    validate_path(&path)?;
    Ok(path)
}

pub(super) fn revalidate(path: &str) -> Result<PathBuf> {
    let canonical = validate_path(path)
        .and_then(canonical_directory)
        .context("Project directory is unavailable")?;
    ensure!(canonical == path, "Project directory is unavailable");
    Ok(canonical.into())
}

/// Components of `path` after lexical `.` and `..` handling, before any symlink
/// resolution. A root such as `/proc/self/cwd` must not pass only because the
/// kernel resolves it to an ordinary directory.
fn lexical_components(path: &Path) -> Vec<&OsStr> {
    let mut parts = Vec::new();
    for component in path.components() {
        match component {
            Component::Normal(name) => parts.push(name),
            Component::ParentDir => {
                parts.pop();
            }
            Component::RootDir | Component::CurDir | Component::Prefix(_) => {}
        }
    }
    parts
}

fn is_proc_or_sys_path(path: &Path) -> bool {
    matches!(
        lexical_components(path).first(),
        Some(first) if *first == "proc" || *first == "sys"
    )
}

fn discover(
    root: &Path,
    same_mount: impl Fn(&fs::File, &OsStr) -> io::Result<bool>,
) -> Result<Discovery> {
    ensure!(
        !is_proc_or_sys_path(root),
        "Choose a root outside /proc or /sys"
    );
    let root = PathBuf::from(canonical_directory(root)?);
    ensure!(
        !root.starts_with("/proc") && !root.starts_with("/sys"),
        "Choose a root outside /proc or /sys"
    );
    let directory = open_canonical_directory(&root).context("Open discovery root")?;
    ensure!(
        !is_proc_or_sysfs(&directory).context("Check discovery filesystem")?,
        "Choose a root outside procfs or sysfs"
    );
    let mut paths = Vec::new();
    let mut entries = fs::read_dir(descriptor_path(&directory)).context("Read discovery root")?;
    for entry in (&mut entries).take(DISCOVERY_ENTRY_LIMIT) {
        let entry = entry.context("Read discovery entry")?;
        let name = entry.file_name();
        let path = root.join(&name);
        let Some(path) = path.to_str().filter(|path| path.len() <= MAX_PATH_BYTES) else {
            continue;
        };
        if same_mount(&directory, &name).context("Check discovery entry")? {
            paths.push(path.to_owned());
        }
    }
    let truncated = entries
        .next()
        .transpose()
        .context("Read discovery entry")?
        .is_some();
    paths.sort_unstable();
    Ok(Discovery { paths, truncated })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{os::unix::fs::PermissionsExt, sync::Arc, time::Duration};

    #[test]
    fn discovery_stops_at_the_entry_limit() {
        let root = tempfile::tempdir().unwrap();
        for index in 0..=DISCOVERY_ENTRY_LIMIT {
            std::fs::create_dir(root.path().join(index.to_string())).unwrap();
        }
        let found = discover(root.path(), is_same_mount_directory).unwrap();
        assert!(found.truncated);
        assert!(!found.paths.is_empty());
        assert!(found.paths.len() <= DISCOVERY_ENTRY_LIMIT);
    }

    #[test]
    fn discovery_refuses_proc_roots_that_resolve_elsewhere() {
        // Both spellings resolve to the calling process's cwd, an ordinary
        // directory, so only the unresolved components can reject them.
        for root in ["/proc/self/cwd", "/sys/../proc/self/cwd"] {
            let error = discover(Path::new(root), is_same_mount_directory).unwrap_err();
            assert_eq!(
                error.to_string(),
                "Choose a root outside /proc or /sys",
                "{root}"
            );
        }
    }

    #[test]
    fn discovery_refuses_mount_crossings() {
        use std::os::unix::fs::MetadataExt;

        let root = open_canonical_directory(Path::new("/")).unwrap();
        let mounted = open_canonical_directory(Path::new("/proc")).unwrap();
        assert_ne!(
            root.metadata().unwrap().dev(),
            mounted.metadata().unwrap().dev()
        );
        assert!(!is_same_mount_directory(&root, OsStr::new("proc")).unwrap());
    }

    #[test]
    fn discovery_omits_a_child_on_another_mount() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let project = root.join("project");
        let mounted = root.join("mounted");
        fs::create_dir(&project).unwrap();
        fs::create_dir(&mounted).unwrap();
        assert_eq!(
            discover(&root, is_same_mount_directory).unwrap().paths,
            [mounted.to_str().unwrap(), project.to_str().unwrap()]
        );

        let mount_name = mounted.file_name().unwrap();
        let found = discover(&root, |directory, name| {
            Ok(name != mount_name && is_same_mount_directory(directory, name)?)
        })
        .unwrap();
        assert_eq!(found.paths, [project.to_str().unwrap()]);
        assert!(!found.truncated);
    }

    #[test]
    fn opening_a_canonical_directory_refuses_a_replaced_parent() {
        let root = tempfile::tempdir().unwrap();
        let parent = root.path().join("parent");
        let path = parent.join("project");
        fs::create_dir_all(&path).unwrap();
        let canonical = path.canonicalize().unwrap();
        let moved = root.path().join("moved");
        fs::rename(&parent, &moved).unwrap();
        std::os::unix::fs::symlink(&moved, &parent).unwrap();

        assert!(canonical.is_dir());
        assert!(open_canonical_directory(&canonical).is_err());
    }

    #[tokio::test]
    async fn project_pty_uses_the_registered_directory_and_refuses_stale_restarts() {
        use devdeck_persistence::Store;
        use devdeck_terminal::{Engine, ScopeManager, SessionState};
        use std::{fs::File, os::unix::fs::symlink};

        let root = tempfile::tempdir().unwrap();
        let project_path = root.path().join("working directory");
        std::fs::create_dir(&project_path).unwrap();
        let alias = root.path().join("alias");
        symlink(&project_path, &alias).unwrap();
        // Exercise the real PTY with the existing injectable scope manager.
        let run = root.path().join("run");
        std::fs::write(&run, "#!/bin/sh\nshift 6\nexec \"$@\"\n").unwrap();
        std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o700)).unwrap();
        let (engine, changes) = Engine::with_scope_manager(
            vec![],
            ScopeManager {
                run,
                ctl: crate::test_scope_control(root.path()),
            },
        );
        let store = Store::open(&root.path().join("devdeck.sqlite"))
            .await
            .unwrap();
        let app = App::assemble(
            store,
            Arc::new(engine),
            changes,
            File::open(root.path()).unwrap(),
        );
        let project = app.register_project(alias.to_str().unwrap()).await.unwrap();
        let session = app
            .launch_project(&project.id, "/bin/sh".into())
            .await
            .unwrap();
        assert_eq!(
            session.launch.project_id.as_deref(),
            Some(project.id.as_str())
        );
        assert_eq!(session.launch.cwd, project_path.canonicalize().unwrap());

        let output = tokio::time::timeout(Duration::from_secs(4), async {
            loop {
                let state = app.engine().session(&session.id).unwrap();
                if state.state == SessionState::Running {
                    break;
                }
                assert!(!state.state.finished(), "{:?}", state.error);
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            app.engine()
                .input(&session.id, b"pwd -P\nexit\n".to_vec())
                .await
                .unwrap();
            let mut offset = 0;
            let mut output = Vec::new();
            loop {
                let chunk = app.engine().read(&session.id, offset).await.unwrap();
                offset = chunk.offset + chunk.bytes.len() as u64;
                output.extend(chunk.bytes);
                if chunk.finished {
                    break String::from_utf8(output).unwrap();
                }
            }
        })
        .await
        .unwrap();
        assert!(
            output.contains(&format!("{}\r\n", session.launch.cwd.display())),
            "{output:?}"
        );
        let engine = app.engine();
        engine.join(&session.id).await.unwrap();
        // Model a directory disappearing after registration but before the
        // supervisor reaches spawn (for example during the initial SQLite write).
        let mut delayed = session.launch.clone();
        delayed.executable = "/bin/true".into();
        delayed.args.clear();
        let delayed = engine.register("Delayed project shell", delayed).unwrap();
        engine.save(&delayed.id).await.unwrap();
        std::fs::remove_dir(&project_path).unwrap();
        engine.start(&delayed.id).unwrap();
        tokio::time::timeout(Duration::from_secs(4), engine.join(&delayed.id))
            .await
            .unwrap()
            .unwrap();
        let rejected = engine.session(&delayed.id).unwrap();
        assert_eq!(rejected.state, SessionState::Failed);
        assert_eq!(rejected.pid, None);
        assert_eq!(
            rejected.error.as_deref(),
            Some("Project directory is unavailable")
        );
        let error = app.launch(&session.name, session.launch).await.unwrap_err();
        assert!(
            error
                .to_string()
                .contains("Project directory is unavailable")
        );
        app.shutdown().await.unwrap();
        app.close().await.unwrap();
    }
}
