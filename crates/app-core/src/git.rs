//! Read-only inspection of registered projects using Git's porcelain v2 format.
use crate::{App, projects::revalidate};
use anyhow::{Context, Result};
use devdeck_terminal::directory::{descriptor_path, open_canonical_directory};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    ffi::{OsStr, OsString, c_int},
    future::Future,
    io,
    os::unix::ffi::OsStrExt,
    path::{Component, Path, PathBuf},
    process::{ExitStatus, Stdio},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, BufReader},
    process::{Child, ChildStdout, Command},
    time::{Instant, timeout, timeout_at},
};

pub(crate) const GIT: &str = "/usr/bin/git";
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
const EMPTY_SHA256_TREE: &str = "6ef19b41225c5369f1c104d45d8d85efa9b057b53b14b4b9b939dd74decc5321";
const STATUS_TIMEOUT: Duration = Duration::from_secs(3);
const OUTPUT_LIMIT: usize = 256 * 1024;
const ERROR_LIMIT: usize = 8 * 1024;

#[derive(Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum GitInspection {
    Ready { status: GitStatus },
    NotRepository,
    DirectoryUnavailable,
    RepositoryChanged,
    UnstableObservation,
    TimedOut,
    OutputLimit,
    Failed,
}

#[derive(Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct GitStatus {
    pub head: GitHead,
    pub upstream: Option<GitUpstream>,
    pub changes: Vec<GitChange>,
}

#[derive(Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum GitHead {
    Unborn { branch: String },
    Detached { commit: String },
    Branch { branch: String },
}

#[derive(Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct GitUpstream {
    pub branch: String,
    pub ahead: Option<u64>,
    pub behind: Option<u64>,
}

#[derive(Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitChange {
    pub kind: GitChangeKind,
    /// Porcelain XY, where X is the index state and Y is the worktree state.
    pub code: String,
    /// Repository-relative path bytes, including names that are not UTF-8.
    pub path: Vec<u8>,
    pub original_path: Option<Vec<u8>>,
}

#[derive(Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum GitChangeKind {
    Tracked,
    Conflicted,
    Untracked,
}

impl App {
    pub async fn project_git_status(&self, id: &str) -> Result<GitInspection> {
        let project = self.registered_project(id).await?;
        let deadline = Instant::now() + STATUS_TIMEOUT;
        let directory = timeout_at(
            deadline,
            tokio::task::spawn_blocking(move || {
                #[cfg(test)]
                if project.path.ends_with("stall-preflight") {
                    std::thread::sleep(Duration::from_secs(5));
                }
                let path = revalidate(&project.path)?;
                open_canonical_directory(&path).context("Open project directory")
            }),
        )
        .await;
        match directory {
            Err(_) => Ok(GitInspection::TimedOut),
            Ok(task) => {
                let Ok(directory) = task.context("Check project directory")? else {
                    return Ok(GitInspection::DirectoryUnavailable);
                };
                Ok(inspect(&descriptor_path(&directory), deadline).await)
            }
        }
    }
}

pub(crate) fn git_command(directory: &Path) -> Command {
    let mut command = Command::new(GIT);
    command
        .current_dir(directory)
        .env_clear()
        .env("LC_ALL", "C")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        // Keep inspection inside the registered working tree, without Git's
        // usual discovery of a repository in an ancestor directory.
        .env("GIT_DIR", ".git")
        .env("GIT_WORK_TREE", ".")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ALLOW_PROTOCOL", "")
        .env("GIT_ATTR_NOSYSTEM", "1")
        .args([
            "--no-pager",
            "-c",
            "core.untrackedCache=false",
            "-c",
            "status.submoduleSummary=false",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

pub(crate) fn worktree_command(directory: &Path) -> Command {
    let mut command = git_command(directory);
    command.args(["-c", "core.fsmonitor=false"]);
    command
}

async fn inspect(directory: &Path, deadline: Instant) -> GitInspection {
    match read_status(directory, deadline, || {}).await {
        Ok(status) => GitInspection::Ready { status },
        Err(outcome) => outcome,
    }
}

fn filter_names(output: &[u8]) -> impl Iterator<Item = &[u8]> {
    output.split(|byte| *byte == 0).filter_map(|key| {
        let name = key.strip_prefix(b"filter.")?;
        let end = name.iter().rposition(|byte| *byte == b'.')?;
        Some(&name[..end])
    })
}

fn status_command(directory: &Path, filters: &BTreeSet<&[u8]>) -> Command {
    let mut command = worktree_command(directory);
    // Git propagates these -c settings to the status calls it makes in submodules.
    for name in filters {
        for setting in [".clean=", ".smudge=", ".process=", ".required=false"] {
            let mut key = OsString::from("filter.");
            key.push(OsStr::from_bytes(name));
            key.push(setting);
            command.arg("-c").arg(key);
        }
    }
    command.args([
        "status",
        "--porcelain=v2",
        "--branch",
        "--ahead-behind",
        "-z",
        "--untracked-files=all",
        "--ignore-submodules=none",
    ]);
    command
}

fn gitlink_command(directory: &Path, empty_tree: &str) -> Command {
    let mut command = worktree_command(directory);
    // A repository-configured diff.orderFile is read even with --raw; a missing
    // file would fail this preflight, so neutralise it with the null file.
    command.args([
        "-c",
        "diff.orderFile=/dev/null",
        "diff",
        "--cached",
        "--raw",
        "-z",
        "--no-ext-diff",
        "--no-textconv",
        "--no-renames",
        "--no-relative",
        "--ignore-submodules=none",
        empty_tree,
        "--",
    ]);
    command
}

fn branch_command(directory: &Path) -> Command {
    let mut command = worktree_command(directory);
    command.args(["branch", "--show-current"]);
    command
}

async fn current_branch(directory: &Path, deadline: Instant) -> Result<Vec<u8>, GitInspection> {
    let (exit, mut branch, stderr) =
        run_git(&mut branch_command(directory), deadline, read_output).await?;
    if !exit.success() {
        return Err(if stderr.starts_with(b"fatal: not a git repository") {
            GitInspection::NotRepository
        } else {
            GitInspection::Failed
        });
    }
    if branch.last() == Some(&b'\n') {
        branch.pop();
    }
    Ok(branch)
}

fn filter_config_command(directory: &Path) -> Command {
    let mut command = git_command(directory);
    command.args([
        "config",
        "--null",
        "--name-only",
        "--get-regexp",
        r"^filter\.",
    ]);
    command
}

fn fsmonitor_config_command(directory: &Path) -> Command {
    let mut command = git_command(directory);
    command.args(["config", "--null", "--get-all", "core.fsmonitor"]);
    command
}

async fn read_config(command: &mut Command, deadline: Instant) -> Result<Vec<u8>, GitInspection> {
    let (exit, output, stderr) = run_git(command, deadline, read_output).await?;
    if !exit.success() && !(exit.code() == Some(1) && stderr.is_empty()) {
        return Err(GitInspection::Failed);
    }
    Ok(output)
}

#[derive(PartialEq, Eq)]
struct InspectionInputs {
    directory: PathBuf,
    links: Vec<u8>,
    filter_keys: Vec<u8>,
    fsmonitor: Vec<u8>,
}

/// Names of the Git filter drivers configured for a project, sorted and unique.
pub(crate) async fn configured_filter_names(
    directory: &Path,
) -> Result<Vec<Vec<u8>>, GitInspection> {
    let inputs = inspection_inputs(directory, Instant::now() + STATUS_TIMEOUT).await?;
    let names: BTreeSet<Vec<u8>> = inputs
        .iter()
        .flat_map(|repo| filter_names(&repo.filter_keys))
        .map(<[u8]>::to_vec)
        .collect();
    Ok(names.into_iter().collect())
}

/// Porcelain status with fsmonitor disabled and the given filter drivers neutralised.
pub(crate) fn hardened_status_command(directory: &Path, filters: &[Vec<u8>]) -> Command {
    let names: BTreeSet<&[u8]> = filters.iter().map(Vec::as_slice).collect();
    status_command(directory, &names)
}

async fn inspection_inputs(
    directory: &Path,
    deadline: Instant,
) -> Result<Vec<InspectionInputs>, GitInspection> {
    let mut inputs = Vec::new();
    let mut directories = vec![PathBuf::from(directory)];
    while let Some(repo) = directories.pop() {
        if repo != directory {
            match current_branch(&repo, deadline).await {
                Ok(_) => (),
                // A gitlink may have no initialized worktree.
                Err(GitInspection::NotRepository) => continue,
                Err(error) => return Err(error),
            }
        }
        // Status checks dirty gitlinks with Git subprocesses that read their own
        // config and attributes. Collect their driver names before status.
        let (mut exit, mut links, stderr) = run_git(
            &mut gitlink_command(&repo, EMPTY_TREE),
            deadline,
            read_gitlinks,
        )
        .await?;
        if !exit.success() && stderr.starts_with(b"fatal: bad revision") {
            (exit, links, _) = run_git(
                &mut gitlink_command(&repo, EMPTY_SHA256_TREE),
                deadline,
                read_gitlinks,
            )
            .await?;
        }
        if !exit.success() {
            return Err(GitInspection::Failed);
        }
        let filter_keys = read_config(&mut filter_config_command(&repo), deadline).await?;
        let fsmonitor = read_config(&mut fsmonitor_config_command(&repo), deadline).await?;
        for path in links
            .split(|byte| *byte == 0)
            .filter(|path| !path.is_empty())
        {
            let path = Path::new(OsStr::from_bytes(path));
            if !path
                .components()
                .all(|component| matches!(component, Component::Normal(_)))
            {
                return Err(GitInspection::Failed);
            }
            let child = repo.join(path);
            let metadata = timeout_at(deadline, tokio::fs::symlink_metadata(&child))
                .await
                .map_err(|_| GitInspection::TimedOut)?;
            match metadata {
                Ok(metadata) if metadata.is_dir() => directories.push(child),
                Ok(_) => (),
                Err(error) if error.kind() == io::ErrorKind::NotFound => (),
                Err(_) => return Err(GitInspection::Failed),
            }
        }
        inputs.push(InspectionInputs {
            directory: repo,
            links,
            filter_keys,
            fsmonitor,
        });
    }
    Ok(inputs)
}

async fn read_status(
    directory: &Path,
    deadline: Instant,
    mut before_status: impl FnMut(),
) -> Result<GitStatus, GitInspection> {
    for _ in 0..2 {
        let before = current_branch(directory, deadline).await?;
        let inputs = inspection_inputs(directory, deadline).await?;
        let filters: BTreeSet<_> = inputs
            .iter()
            .flat_map(|repo| filter_names(&repo.filter_keys))
            .collect();
        if filters.iter().any(|name| name.contains(&b'=')) {
            return Err(GitInspection::Failed);
        }
        before_status();
        let (exit, output, _) = run_git(
            &mut status_command(directory, &filters),
            deadline,
            read_output,
        )
        .await?;
        let after = current_branch(directory, deadline).await.map_err(|error| {
            if error == GitInspection::NotRepository {
                GitInspection::RepositoryChanged
            } else {
                error
            }
        })?;
        if inspection_inputs(directory, deadline).await? != inputs {
            return Err(GitInspection::RepositoryChanged);
        }
        if !exit.success() {
            return Err(GitInspection::Failed);
        }
        let (status, observed) =
            parse_status(&output, before.is_empty()).ok_or(GitInspection::Failed)?;
        let expected = if before.is_empty() {
            b"(detached)"
        } else {
            before.as_slice()
        };
        if before == after && observed == expected {
            return Ok(status);
        }
    }
    Err(GitInspection::UnstableObservation)
}

async fn run_git<F: Future<Output = io::Result<Vec<u8>>>>(
    command: &mut Command,
    deadline: Instant,
    read_stdout: impl FnOnce(ChildStdout) -> F,
) -> Result<(ExitStatus, Vec<u8>, Vec<u8>), GitInspection> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err(GitInspection::TimedOut);
    }
    let mut child = GitProcess::spawn(command).map_err(|_| GitInspection::Failed)?;
    capture(&mut child, remaining, read_stdout)
        .await
        .map_err(|error| match error.kind() {
            io::ErrorKind::TimedOut => GitInspection::TimedOut,
            io::ErrorKind::FileTooLarge => GitInspection::OutputLimit,
            _ => GitInspection::Failed,
        })
}

struct GitProcess(Child);

impl GitProcess {
    fn spawn(command: &mut Command) -> io::Result<Self> {
        command
            .process_group(0)
            .kill_on_drop(true)
            .spawn()
            .map(Self)
    }

    fn kill_group(&self) {
        unsafe extern "C" {
            fn killpg(pgrp: c_int, sig: c_int) -> c_int;
        }
        const SIGKILL: c_int = 9; // Linux

        if let Some(pid) = self.0.id().and_then(|pid| c_int::try_from(pid).ok())
            && pid > 1
        {
            // SAFETY: The child was spawned as leader of its own group and still
            // has an unreaped PID, so this group ID cannot have been reassigned.
            unsafe { killpg(pid, SIGKILL) };
        }
    }
}

impl Drop for GitProcess {
    fn drop(&mut self) {
        self.kill_group();
    }
}

async fn capture<F: Future<Output = io::Result<Vec<u8>>>>(
    process: &mut GitProcess,
    deadline: Duration,
    read_stdout: impl FnOnce(ChildStdout) -> F,
) -> io::Result<(ExitStatus, Vec<u8>, Vec<u8>)> {
    let child = &mut process.0;
    let stdout = child.stdout.take().expect("Git stdout is piped");
    let stderr = child.stderr.take().expect("Git stderr is piped");
    let result = timeout(deadline, async {
        // Keep the leader's PID reserved until both pipes close. A descendant
        // can keep a pipe open even after the leader has exited.
        let (stdout, stderr) =
            tokio::try_join!(read_stdout(stdout), read_limited(stderr, ERROR_LIMIT))?;
        Ok((child.wait().await?, stdout, stderr))
    })
    .await
    .unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()));

    if result.is_err() {
        // Bound reaping if a filesystem operation has left the process stuck
        // in an uninterruptible kernel wait.
        process.kill_group();
        let _ = timeout(Duration::from_millis(250), process.0.wait()).await;
    }
    result
}

async fn read_output(pipe: ChildStdout) -> io::Result<Vec<u8>> {
    read_limited(pipe, OUTPUT_LIMIT).await
}

async fn read_limited(pipe: impl AsyncRead + Unpin, limit: usize) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    pipe.take((limit + 1) as u64)
        .read_to_end(&mut bytes)
        .await?;
    if bytes.len() > limit {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    Ok(bytes)
}

async fn read_gitlinks(pipe: ChildStdout) -> io::Result<Vec<u8>> {
    let mut reader = BufReader::new(pipe);
    let mut header = Vec::new();
    let mut paths = Vec::new();
    loop {
        header.clear();
        if (&mut reader).take(256).read_until(0, &mut header).await? == 0 {
            return Ok(paths);
        }
        if !header.ends_with(b"\0") {
            return Err(io::ErrorKind::InvalidData.into());
        }
        // Raw entries consist of a mode/object header and one NUL-terminated
        // path because rename detection is disabled. Keep only gitlink paths.
        let path = if header.split(|byte| *byte == b' ').nth(1) == Some(b"160000") {
            &mut paths
        } else {
            header.clear();
            &mut header
        };
        let budget = OUTPUT_LIMIT - path.len() + 1;
        let length = (&mut reader)
            .take(budget as u64)
            .read_until(0, path)
            .await?;
        if path.len() > OUTPUT_LIMIT {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        if length == 0 || !path.ends_with(b"\0") {
            return Err(io::ErrorKind::InvalidData.into());
        }
    }
}

fn parse_status(output: &[u8], detached: bool) -> Option<(GitStatus, &[u8])> {
    let mut oid = None;
    let mut branch = None;
    let mut upstream = None;
    let mut divergence = None;
    let mut changes = Vec::new();
    let mut records = output.strip_suffix(b"\0")?.split(|byte| *byte == 0);

    while let Some(record) = records.next() {
        if let Some(value) = record.strip_prefix(b"# branch.oid ") {
            oid = Some(value);
        } else if let Some(value) = record.strip_prefix(b"# branch.head ") {
            branch = Some(value);
        } else if let Some(value) = record.strip_prefix(b"# branch.upstream ") {
            upstream = Some(text(value));
        } else if let Some(value) = record.strip_prefix(b"# branch.ab ") {
            let (ahead, behind) = std::str::from_utf8(value).ok()?.split_once(' ')?;
            divergence = Some((
                ahead.strip_prefix('+')?.parse().ok()?,
                behind.strip_prefix('-')?.parse().ok()?,
            ));
        } else if !record.starts_with(b"# ") {
            changes.push(parse_change(record, &mut records)?);
        }
    }

    let branch = branch?;
    let head = match (oid?, branch, detached) {
        (b"(initial)", branch, _) => GitHead::Unborn {
            branch: text(branch),
        },
        // The literal branch name and detached HEAD have the same field value.
        (oid, b"(detached)", true) => GitHead::Detached { commit: text(oid) },
        (_, branch, _) => GitHead::Branch {
            branch: text(branch),
        },
    };
    let upstream = upstream.map(|branch| GitUpstream {
        branch,
        ahead: divergence.map(|(ahead, _)| ahead),
        behind: divergence.map(|(_, behind)| behind),
    });
    Some((
        GitStatus {
            head,
            upstream,
            changes,
        },
        branch,
    ))
}

fn parse_change<'a>(
    record: &'a [u8],
    records: &mut impl Iterator<Item = &'a [u8]>,
) -> Option<GitChange> {
    let (kind, fields) = match record.first()? {
        b'?' => (GitChangeKind::Untracked, 2),
        b'1' => (GitChangeKind::Tracked, 9),
        b'2' => (GitChangeKind::Tracked, 10),
        b'u' => (GitChangeKind::Conflicted, 11),
        _ => return None,
    };
    // A type-2 entry's destination ends the current record. Its source is
    // the next NUL field, regardless of which bytes start that field.
    let original_path = if record.starts_with(b"2 ") {
        Some(records.next()?.to_vec())
    } else {
        None
    };
    let mut parts = record.splitn(fields, |byte| *byte == b' ');
    parts.next()?;
    let field = parts.next()?;
    let (code, path) = if kind == GitChangeKind::Untracked {
        ("??".into(), field)
    } else {
        let submodule = parts.next()?;
        let code = if field.get(1) == Some(&b'.')
            && submodule.starts_with(b"S")
            && submodule.get(1..) != Some(b"...")
        {
            format!("{}M", char::from(*field.first()?))
        } else {
            text(field)
        };
        (code, parts.nth(fields - 4)?)
    };
    Some(GitChange {
        kind,
        code,
        path: path.to_vec(),
        original_path,
    })
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn inspection_invokes_only_the_expected_read_only_git_commands() {
        let directory = Path::new("/project with spaces");
        let filters = BTreeSet::from([b"fixture.driver".as_slice()]);
        let commands: [(Command, &[&str]); 6] = [
            (
                branch_command(directory),
                &["-c", "core.fsmonitor=false", "branch", "--show-current"],
            ),
            (
                filter_config_command(directory),
                &[
                    "config",
                    "--null",
                    "--name-only",
                    "--get-regexp",
                    r"^filter\.",
                ],
            ),
            (
                fsmonitor_config_command(directory),
                &["config", "--null", "--get-all", "core.fsmonitor"],
            ),
            (
                gitlink_command(directory, EMPTY_TREE),
                &[
                    "-c",
                    "core.fsmonitor=false",
                    "-c",
                    "diff.orderFile=/dev/null",
                    "diff",
                    "--cached",
                    "--raw",
                    "-z",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--no-renames",
                    "--no-relative",
                    "--ignore-submodules=none",
                    "4b825dc642cb6eb9a060e54bf8d69288fbee4904",
                    "--",
                ],
            ),
            (
                gitlink_command(directory, EMPTY_SHA256_TREE),
                &[
                    "-c",
                    "core.fsmonitor=false",
                    "-c",
                    "diff.orderFile=/dev/null",
                    "diff",
                    "--cached",
                    "--raw",
                    "-z",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--no-renames",
                    "--no-relative",
                    "--ignore-submodules=none",
                    "6ef19b41225c5369f1c104d45d8d85efa9b057b53b14b4b9b939dd74decc5321",
                    "--",
                ],
            ),
            (
                status_command(directory, &filters),
                &[
                    "-c",
                    "core.fsmonitor=false",
                    "-c",
                    "filter.fixture.driver.clean=",
                    "-c",
                    "filter.fixture.driver.smudge=",
                    "-c",
                    "filter.fixture.driver.process=",
                    "-c",
                    "filter.fixture.driver.required=false",
                    "status",
                    "--porcelain=v2",
                    "--branch",
                    "--ahead-behind",
                    "-z",
                    "--untracked-files=all",
                    "--ignore-submodules=none",
                ],
            ),
        ];
        for (command, suffix) in commands {
            let command = command.as_std();
            assert_eq!(command.get_program(), GIT);
            assert_eq!(command.get_current_dir(), Some(directory));
            let prefix = [
                "--no-pager",
                "-c",
                "core.untrackedCache=false",
                "-c",
                "status.submoduleSummary=false",
            ];
            assert_eq!(
                command.get_args().collect::<Vec<_>>(),
                [&prefix, suffix].concat()
            );
            for name in ["GIT_OPTIONAL_LOCKS", "GIT_TERMINAL_PROMPT"] {
                assert_eq!(
                    command.get_envs().find(|(key, _)| *key == name),
                    Some((OsStr::new(name), Some(OsStr::new("0"))))
                );
            }
        }
    }

    fn fixture_git(repo: &Path, args: &[&str]) {
        let result = std::process::Command::new(GIT)
            .current_dir(repo)
            .env_clear()
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .args(args)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{args:?}: {}",
            text(&result.stderr)
        );
    }

    fn init(repo: &Path) {
        fixture_git(repo, &["init", "--initial-branch=main", "--template="]);
    }

    #[tokio::test]
    async fn gitlink_preflight_ignores_an_unrelated_diff_order_file() {
        let repo = tempfile::tempdir().unwrap();
        init(repo.path());
        // Git reads diff.orderFile only when the cached --raw diff has entries,
        // so the index needs a staged file for the preflight to reach it.
        std::fs::write(repo.path().join("staged"), b"staged change").unwrap();
        fixture_git(repo.path(), &["update-index", "--add", "--", "staged"]);
        std::fs::write(repo.path().join("untracked"), b"pending change").unwrap();
        // The status itself never reads diff.orderFile; only the --raw gitlink
        // preflight does, and a missing file would fail it.
        fixture_git(
            repo.path(),
            &["config", "diff.orderFile", "missing-order-file"],
        );
        let result = read_status(repo.path(), Instant::now() + STATUS_TIMEOUT, || {})
            .await
            .unwrap();
        assert_eq!(result.changes.len(), 2);
    }

    #[tokio::test]
    async fn discards_status_when_config_changes_between_preflight_and_status() {
        let repo = tempfile::tempdir().unwrap();
        init(repo.path());
        std::fs::write(repo.path().join("untracked"), b"pending change").unwrap();
        for (key, value) in [
            ("filter.new-driver.required", "false"),
            ("core.fsmonitor", "true"),
        ] {
            let result = read_status(repo.path(), Instant::now() + STATUS_TIMEOUT, || {
                fixture_git(repo.path(), &["config", key, value]);
            })
            .await;
            assert_eq!(result, Err(GitInspection::RepositoryChanged), "{key}");
        }
    }

    #[tokio::test]
    async fn discards_status_when_gitlinks_or_their_filter_keys_change() {
        let repo = tempfile::tempdir().unwrap();
        init(repo.path());
        let sub = repo.path().join("sub");
        std::fs::create_dir(&sub).unwrap();
        init(&sub);
        let result = read_status(repo.path(), Instant::now() + STATUS_TIMEOUT, || {
            fixture_git(
                repo.path(),
                &[
                    "update-index",
                    "--add",
                    "--cacheinfo",
                    "160000",
                    "1111111111111111111111111111111111111111",
                    "sub",
                ],
            );
        })
        .await;
        assert_eq!(result, Err(GitInspection::RepositoryChanged));

        // The same driver already exists in the parent. Comparing only the union
        // of drivers would miss the new submodule setting.
        fixture_git(repo.path(), &["config", "filter.fixture.required", "false"]);
        let result = read_status(repo.path(), Instant::now() + STATUS_TIMEOUT, || {
            fixture_git(&sub, &["config", "filter.fixture.required", "false"]);
        })
        .await;
        assert_eq!(result, Err(GitInspection::RepositoryChanged));
    }

    #[tokio::test]
    async fn retries_once_when_branch_changes_and_discards_a_second_mismatch() {
        let repo = tempfile::tempdir().unwrap();
        init(repo.path());
        let head = repo.path().join(".git/HEAD");
        let mut attempts = 0;
        let result = read_status(repo.path(), Instant::now() + STATUS_TIMEOUT, || {
            attempts += 1;
            if attempts == 1 {
                std::fs::write(&head, b"ref: refs/heads/next\n").unwrap();
            }
        })
        .await
        .unwrap();
        assert_eq!(attempts, 2);
        assert_eq!(
            result.head,
            GitHead::Unborn {
                branch: "next".into()
            }
        );

        let mut attempts = 0;
        let result = read_status(repo.path(), Instant::now() + STATUS_TIMEOUT, || {
            attempts += 1;
            let branch = if attempts == 1 { "main" } else { "next" };
            std::fs::write(&head, format!("ref: refs/heads/{branch}\n")).unwrap();
        })
        .await;
        assert_eq!(attempts, 2);
        assert_eq!(result, Err(GitInspection::UnstableObservation));
    }

    #[test]
    fn submodule_dirtiness_marks_the_worktree_modified_without_changing_the_index_code() {
        let mut records = std::iter::empty();
        let change = parse_change(
            b"1 A. S..U 000000 160000 160000 000 123 sub module",
            &mut records,
        )
        .unwrap();
        assert_eq!(change.code, "AM");
        assert_eq!(change.path, b"sub module");
    }

    #[test]
    fn copy_consumes_exactly_one_original_path_field() {
        let (status, _) = parse_status(
            concat!(
                "# branch.oid 123\0# branch.head main\0",
                "2 C. N... 100644 100644 100644 123 123 C100 -new path\n\0",
                "# branch.head not a header\0? following file\0",
            )
            .as_bytes(),
            false,
        )
        .unwrap();
        assert_eq!(
            status.head,
            GitHead::Branch {
                branch: "main".into()
            }
        );
        assert_eq!(status.changes.len(), 2);
        assert_eq!(status.changes[0].code, "C.");
        assert_eq!(status.changes[0].path, b"-new path\n");
        assert_eq!(
            status.changes[0].original_path.as_deref(),
            Some(b"# branch.head not a header".as_slice())
        );
        assert_eq!(status.changes[1].path, b"following file");
    }

    #[tokio::test]
    async fn deadline_kills_and_reaps_the_owned_child() {
        let mut child = GitProcess::spawn(
            Command::new("/usr/bin/sleep")
                .arg("30")
                .stdout(Stdio::piped())
                .stderr(Stdio::piped()),
        )
        .unwrap();
        let error = capture(&mut child, Duration::from_millis(40), read_output)
            .await
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(child.0.id().is_none(), "child must already be reaped");
        let exit = child.0.try_wait().unwrap().expect("child must be reaped");
        use std::os::unix::process::ExitStatusExt;
        assert_eq!(exit.signal(), Some(9), "sleep must exit via SIGKILL");
    }

    #[tokio::test]
    async fn deadline_kills_a_stalled_descendant_after_the_leader_exits() {
        let mut child = GitProcess::spawn(
            Command::new("/bin/sh")
                .args(["-c", "/usr/bin/sleep 10 & echo $!"])
                .stdout(Stdio::piped())
                .stderr(Stdio::piped()),
        )
        .unwrap();
        let mut stdout = BufReader::new(child.0.stdout.take().unwrap());
        let mut pid = String::new();
        timeout(Duration::from_secs(1), stdout.read_line(&mut pid))
            .await
            .unwrap()
            .unwrap();
        let stat_path = format!("/proc/{}/stat", pid.trim().parse::<u32>().unwrap());
        let running = || match std::fs::read_to_string(&stat_path) {
            Ok(stat) => !stat.rsplit_once(") ").unwrap().1.starts_with('Z'),
            Err(error) if error.kind() == io::ErrorKind::NotFound => false,
            Err(error) => panic!("Cannot check the descendant: {error}"),
        };
        assert!(running());
        child.0.stdout = Some(stdout.into_inner());
        let error = capture(&mut child, Duration::from_millis(40), read_output)
            .await
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(child.0.id().is_none(), "leader must already be reaped");
        timeout(Duration::from_millis(500), async {
            while running() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("descendant survived the inspection deadline");
    }

    #[tokio::test]
    async fn stalled_directory_preflight_times_out_within_the_status_deadline() {
        let root = tempfile::tempdir().unwrap();
        let repo = root.path().join("stall-preflight");
        std::fs::create_dir(&repo).unwrap();
        init(&repo);
        let app = App::open(&root.path().join("data")).await.unwrap();
        let project = app.register_project(repo.to_str().unwrap()).await.unwrap();
        let started = std::time::Instant::now();
        let result = app.project_git_status(&project.id).await.unwrap();
        assert_eq!(result, GitInspection::TimedOut);
        assert!(started.elapsed() < STATUS_TIMEOUT + Duration::from_secs(1));
        app.close().await.unwrap();
    }
}
