//! Derives, reviews and applies the patch produced by a successful attempt.
//!
//! Derivation runs on the host after the sandbox has stopped, against the
//! disposable snapshot. Git reads the project's objects through an alternates
//! link and writes only into a scratch repository, so the project is untouched.
//! Application changes the project working tree only after its state, the
//! approval digest and `git apply --check` all pass, and never commits.
use super::snapshot::{self, ObjectStore};
use crate::{App, git, git::git_command, projects::revalidate};
use anyhow::{Context, Result, ensure};
use devdeck_terminal::directory::{descriptor_path, open_canonical_directory};
use serde::Deserialize;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::{
    fs::File,
    path::{Path, PathBuf},
    process::Stdio,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
};

pub(super) const PATCH_LIMIT: usize = 1024 * 1024;
const PATH_LIMIT: usize = 4096;
const ERROR_LIMIT: usize = 2048;
const LIST_LIMIT: usize = 8 * 1024 * 1024;
/// Hard cap on the bootstrap's workspace export document.
const EXPORT_LIMIT: usize = 2 * 1024 * 1024;
const EXPORT_FILES: usize = 1000;

/// Result of deriving the patch of one successful attempt.
pub(super) struct Record {
    pub(super) base: String,
    pub(super) digest: String,
    pub(super) patch: String,
    pub(super) rejected: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchView {
    pub(super) attempt: String,
    pub(super) base: String,
    pub(super) digest: String,
    pub(super) state: String,
    pub(super) reason: String,
    pub(super) patch: String,
}

/// Source-directory derivation used by the host-side fixtures in the tests.
#[cfg(test)]
pub(super) async fn derive(
    source: &Path,
    base: &str,
    objects: &ObjectStore,
    scratch: &Path,
) -> Record {
    match derive_patch(source, base, objects, scratch).await {
        Ok((digest, patch)) => Record {
            base: base.into(),
            digest,
            patch,
            rejected: None,
        },
        Err(error) => Record {
            base: base.into(),
            digest: String::new(),
            patch: String::new(),
            rejected: Some(format!("{error:#}")),
        },
    }
}

#[cfg(test)]
async fn derive_patch(
    source: &Path,
    base: &str,
    objects: &ObjectStore,
    scratch: &Path,
) -> Result<(String, String)> {
    ensure!(
        !exists(&source.join(".git"))?,
        "The sandbox created Git metadata. The attempt cannot be applied."
    );
    tokio::fs::create_dir_all(scratch).await?;
    let repository = scratch.join("repository");
    let index = scratch.join("index");
    init_repository(scratch, &repository, objects).await?;

    run(
        scratch_git(source, &repository, &index).args(["read-tree", base]),
        None,
        0,
    )
    .await
    .context("Stage the recorded base")?;
    run(
        scratch_git(source, &repository, &index).args(["add", "--update"]),
        None,
        0,
    )
    .await
    .context("Stage modified files")?;
    // Include untracked files even when ignored, because the provider may
    // create them and a patch must describe every change it made.
    let untracked = run(
        scratch_git(source, &repository, &index).args(["ls-files", "-z", "--others"]),
        None,
        LIST_LIMIT,
    )
    .await?;
    if !untracked.is_empty() {
        run(
            scratch_git(source, &repository, &index).args([
                "update-index",
                "--add",
                "-z",
                "--stdin",
            ]),
            Some(&untracked),
            0,
        )
        .await
        .context("Stage new files")?;
    }

    finish(source, &repository, &index, base).await
}

#[cfg(test)]
fn exists(path: &Path) -> Result<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

/// Untrusted export written by the sandbox bootstrap after a successful run.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Export {
    files: BTreeMap<String, String>,
    rejected: Vec<String>,
}

/// Turns the sandbox's workspace export into a reviewable patch. Every path and
/// size is validated again here; the export is never written to a worktree.
pub(super) async fn derive_export(
    export: &[u8],
    base: &str,
    objects: &ObjectStore,
    scratch: &Path,
) -> Record {
    match export_patch(export, base, objects, scratch).await {
        Ok((digest, patch)) => Record {
            base: base.into(),
            digest,
            patch,
            rejected: None,
        },
        Err(error) => Record {
            base: base.into(),
            digest: String::new(),
            patch: String::new(),
            rejected: Some(format!("{error:#}")),
        },
    }
}

async fn export_patch(
    export: &[u8],
    base: &str,
    objects: &ObjectStore,
    scratch: &Path,
) -> Result<(String, String)> {
    ensure!(
        !export.is_empty(),
        "The sandbox returned no workspace export"
    );
    ensure!(
        export.len() <= EXPORT_LIMIT,
        "The workspace export exceeds its size limit"
    );
    let document: Export =
        serde_json::from_slice(export).context("The workspace export is malformed")?;
    ensure!(
        document.rejected.is_empty(),
        "{}",
        document.rejected.join("; ")
    );
    ensure!(
        !document.files.is_empty(),
        "The attempt produced no changes"
    );
    ensure!(
        document.files.len() <= EXPORT_FILES,
        "The workspace export has too many files"
    );
    let total: usize = document.files.values().map(String::len).sum();
    ensure!(
        total <= PATCH_LIMIT,
        "The workspace export exceeds the 1 MiB limit"
    );

    tokio::fs::create_dir_all(scratch).await?;
    let repository = scratch.join("repository");
    let index = scratch.join("index");
    init_repository(scratch, &repository, objects).await?;
    run(
        scratch_git(scratch, &repository, &index).args(["read-tree", base]),
        None,
        0,
    )
    .await
    .context("Stage the recorded base")?;
    let listing = run(
        scratch_git(scratch, &repository, &index).args(["ls-tree", "-r", "-z", base]),
        None,
        LIST_LIMIT,
    )
    .await?;
    let modes = base_modes(&listing)?;
    let mut entries = Vec::new();
    for (path, text) in &document.files {
        validate_path(path)?;
        let mode = match modes.get(path.as_str()).copied() {
            Some(mode @ ("100644" | "100755")) => mode,
            Some(_) => anyhow::bail!("Symlink or type changes are not supported in v1: {path:?}"),
            None => "100644",
        };
        let oid = run(
            scratch_git(scratch, &repository, &index).args(["hash-object", "-w", "--stdin"]),
            Some(text.as_bytes()),
            256,
        )
        .await?;
        let oid = String::from_utf8(oid)?.trim_end().to_owned();
        entries.extend_from_slice(format!("{mode} {oid}\t{path}\n").as_bytes());
    }
    run(
        scratch_git(scratch, &repository, &index).args(["update-index", "--index-info"]),
        Some(&entries),
        0,
    )
    .await
    .context("The export conflicts with the recorded base")?;
    finish(scratch, &repository, &index, base).await
}

/// Maps each blob path of the base tree to its mode.
fn base_modes(listing: &[u8]) -> Result<HashMap<&str, &str>> {
    let mut modes = HashMap::new();
    for record in listing
        .split(|byte| *byte == 0)
        .filter(|record| !record.is_empty())
    {
        let record =
            std::str::from_utf8(record).context("Non-UTF-8 path names are not supported")?;
        let (header, path) = record
            .split_once('\t')
            .context("Invalid Git tree listing")?;
        let mode = header
            .split(' ')
            .next()
            .context("Invalid Git tree listing")?;
        modes.insert(path, mode);
    }
    Ok(modes)
}

pub(super) fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Derives the patch of a staged index against `base`, enforcing the v1 contract.
async fn finish(
    cwd: &Path,
    repository: &Path,
    index: &Path,
    base: &str,
) -> Result<(String, String)> {
    let raw = run(
        scratch_git(cwd, repository, index).args([
            "diff",
            "--cached",
            "--raw",
            "-z",
            "--no-renames",
            "--no-ext-diff",
            "--no-textconv",
            base,
        ]),
        None,
        LIST_LIMIT,
    )
    .await?;
    ensure!(!raw.is_empty(), "The attempt produced no changes");
    check_raw(&raw)?;

    let patch = run(
        scratch_git(cwd, repository, index).args([
            "-c",
            "core.quotePath=false",
            "diff",
            "--cached",
            "--no-renames",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            base,
        ]),
        None,
        PATCH_LIMIT,
    )
    .await
    .context("The patch exceeds the 1 MiB limit or could not be produced")?;
    let patch =
        String::from_utf8(patch).context("Non-UTF-8 text changes are not supported in v1")?;
    check_patch(&patch)?;
    let digest = sha256_hex(patch.as_bytes());
    Ok((digest, patch))
}

async fn init_repository(scratch: &Path, repository: &Path, objects: &ObjectStore) -> Result<()> {
    let mut init = git_command(scratch);
    init.env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .args(["init", "--bare", "-q", "--template=", "--object-format"])
        .arg(objects.format)
        .arg(repository);
    run(&mut init, None, 0)
        .await
        .context("Create scratch repository")?;
    let alternates = repository.join("objects/info/alternates");
    let path = objects
        .path
        .to_str()
        .context("Invalid Git object directory")?;
    tokio::fs::write(alternates, format!("{path}\n")).await?;
    Ok(())
}

fn scratch_git(worktree: &Path, repository: &Path, index: &Path) -> Command {
    let mut command = git_command(worktree);
    command
        .env("GIT_DIR", repository)
        .env("GIT_WORK_TREE", worktree)
        .env("GIT_INDEX_FILE", index)
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .args(["-c", "core.bare=false"]);
    command
}

/// Runs one Git command without a shell. `limit` bounds standard output; pass
/// 0 when the command must print nothing.
async fn run(command: &mut Command, input: Option<&[u8]>, limit: usize) -> Result<Vec<u8>> {
    command
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = command.spawn().context("Start Git")?;
    let stdin = child.stdin.take();
    let mut stdout = child.stdout.take().context("Open Git output")?;
    let mut stderr = child.stderr.take().context("Open Git error output")?;
    let write = async move {
        match (stdin, input) {
            (Some(mut stdin), Some(input)) => stdin.write_all(input).await,
            _ => Ok(()),
        }
    };
    let read = async {
        let mut bytes = Vec::new();
        (&mut stdout)
            .take((limit + 1) as u64)
            .read_to_end(&mut bytes)
            .await?;
        Ok::<_, std::io::Error>(bytes)
    };
    let read_error = async {
        let mut bytes = Vec::new();
        stderr.read_to_end(&mut bytes).await?;
        Ok::<_, std::io::Error>(bytes)
    };
    let (written, bytes, error) = tokio::join!(write, read, read_error);
    let bytes = bytes?;
    let error = error?;
    if bytes.len() > limit {
        child.kill().await.ok();
        child.wait().await.ok();
        anyhow::bail!("Git output exceeds its size limit");
    }
    let status = child.wait().await?;
    if written.is_err() || !status.success() {
        let text = String::from_utf8_lossy(&error[..error.len().min(ERROR_LIMIT)]);
        let text = text.trim();
        if text.is_empty() {
            anyhow::bail!("Git command failed");
        }
        anyhow::bail!("Git command failed: {text}");
    }
    Ok(bytes)
}

/// Parses `git diff --raw -z` and rejects every change outside the v1 contract.
fn check_raw(raw: &[u8]) -> Result<()> {
    let mut fields = raw.split(|byte| *byte == 0);
    while let Some(header) = fields.next() {
        if header.is_empty() {
            break;
        }
        let path = fields.next().context("Invalid Git diff output")?;
        let path = std::str::from_utf8(path).context("Non-UTF-8 path names are not supported")?;
        validate_path(path)?;
        let header = std::str::from_utf8(header).context("Invalid Git diff output")?;
        let fields: Vec<&str> = header.split(' ').collect();
        ensure!(fields.len() == 5, "Invalid Git diff output");
        let (old, new, status) = (fields[0].trim_start_matches(':'), fields[1], fields[4]);
        match status {
            "A" => {
                ensure!(old == "000000", "Unsupported change: {path:?}");
                ensure!(
                    new != "120000",
                    "Symlink changes are not supported in v1: {path:?}"
                );
                ensure!(
                    matches!(new, "100644" | "100755"),
                    "Unsupported file type in v1: {path:?}"
                );
            }
            "M" => {
                ensure!(
                    old != "120000" && new != "120000",
                    "Symlink changes are not supported in v1: {path:?}"
                );
                ensure!(old == new, "Mode changes are not supported in v1: {path:?}");
                ensure!(
                    matches!(new, "100644" | "100755"),
                    "Unsupported file type in v1: {path:?}"
                );
            }
            "T" => {
                ensure!(
                    old != "120000" && new != "120000",
                    "Symlink changes are not supported in v1: {path:?}"
                );
                anyhow::bail!("Type changes are not supported in v1: {path:?}")
            }
            "D" => anyhow::bail!("Deleting files is not supported in v1: {path:?}"),
            _ => anyhow::bail!("Unsupported change in v1: {path:?}"),
        }
    }
    Ok(())
}

/// Accepts only text modifications and additions of regular files, with
/// canonical `a/` and `b/` headers naming the same validated path.
pub(super) fn check_patch(patch: &str) -> Result<()> {
    ensure!(
        patch.len() <= PATCH_LIMIT,
        "The patch exceeds the 1 MiB limit"
    );
    // Path of the current `diff --git` section; `None` before the first header.
    let mut section_path: Option<String> = None;
    // Lines still expected in the current hunk, (old, new). Inside a hunk every line is
    // content, so a removed line such as `--- a/x` is not mistaken for a header. The
    // hunk ends when its counts are used up, so a following header is checked as a header.
    let mut remaining: Option<(u64, u64)> = None;
    for line in patch.lines() {
        if let Some(rest) = line.strip_prefix("diff --git a/") {
            // The second header path repeats the first one: "X b/X".
            ensure!(
                rest.len() >= 3 && (rest.len() - 3) % 2 == 0,
                "Unsupported patch header"
            );
            let size = (rest.len() - 3) / 2;
            ensure!(rest.is_char_boundary(size), "Unsupported patch header");
            let (path, tail) = rest.split_at(size);
            ensure!(tail == format!(" b/{path}"), "Unsupported patch header");
            validate_path(path)?;
            section_path = Some(path.to_owned());
            remaining = None;
            continue;
        }
        let Some(path) = section_path.as_deref() else {
            anyhow::bail!(
                "Patch content before the first diff --git header is not supported in v1"
            );
        };
        if line.starts_with("Binary files ") || line == "GIT binary patch" {
            anyhow::bail!("Binary files are not supported in v1");
        }
        match remaining {
            Some((old, new)) if (old, new) != (0, 0) => {
                remaining = Some(hunk_line_counts(line, old, new)?);
                continue;
            }
            // "\ No newline at end of file" may follow the last line of a finished hunk.
            Some(_) if line.starts_with('\\') => continue,
            _ => remaining = None,
        }
        if let Some(counts) = line.strip_prefix("@@ ") {
            remaining = Some(parse_hunk_counts(counts)?);
        } else if let Some(rest) = line.strip_prefix("--- ") {
            ensure!(
                rest == "/dev/null" || header_path_matches(rest, "a/", path),
                "Patch header path does not match its diff --git section: {line:?}"
            );
        } else if let Some(rest) = line.strip_prefix("+++ ") {
            ensure!(
                header_path_matches(rest, "b/", path),
                "Patch header path does not match its diff --git section: {line:?}"
            );
        } else {
            ensure!(
                line.starts_with("index ")
                    || line == "new file mode 100644"
                    || line == "new file mode 100755",
                "Unsupported patch header: symlink, mode, rename or deletion changes are not supported in v1"
            );
        }
    }
    Ok(())
}

/// Checks a `---`/`+++` path against a section path. Git appends a tab after
/// names that contain spaces, so a trailing tab is ignored.
fn header_path_matches(rest: &str, prefix: &str, path: &str) -> bool {
    let rest = rest.strip_suffix('\t').unwrap_or(rest);
    rest.strip_prefix(prefix) == Some(path)
}

/// Parses the `-start[,count] +start[,count] @@` part of a hunk header and returns the
/// expected (old, new) line counts.
fn parse_hunk_counts(spec: &str) -> Result<(u64, u64)> {
    fn count(range: &str) -> Option<u64> {
        match range.split_once(',') {
            Some((start, count)) => start.parse::<u64>().ok().and(count.parse().ok()),
            None => range.parse::<u64>().ok().map(|_| 1),
        }
    }
    let mut parts = spec.split(' ');
    let old = parts
        .next()
        .and_then(|part| part.strip_prefix('-'))
        .and_then(count);
    let new = parts
        .next()
        .and_then(|part| part.strip_prefix('+'))
        .and_then(count);
    match (old, new, parts.next()) {
        (Some(old), Some(new), Some("@@")) => Ok((old, new)),
        _ => anyhow::bail!("Unsupported hunk header"),
    }
}

/// Consumes one hunk line from the expected (old, new) counts and returns the counts left.
fn hunk_line_counts(line: &str, old: u64, new: u64) -> Result<(u64, u64)> {
    let counts = match line.as_bytes().first() {
        Some(b' ') => old.checked_sub(1).zip(new.checked_sub(1)),
        Some(b'-') => old.checked_sub(1).map(|old| (old, new)),
        Some(b'+') => new.checked_sub(1).map(|new| (old, new)),
        Some(b'\\') => Some((old, new)),
        _ => anyhow::bail!("Unsupported patch content"),
    };
    counts.ok_or_else(|| anyhow::anyhow!("Unsupported patch content: hunk line count mismatch"))
}

fn validate_path(path: &str) -> Result<()> {
    // Attributes are read from the working tree, so a patch that adds or changes
    // .gitattributes could attach a filter driver to a patched path. Refuse any depth.
    ensure!(
        !path
            .split('/')
            .any(|part| part.eq_ignore_ascii_case(".gitattributes")),
        "Changes to .gitattributes are not supported in v1: {path:?}"
    );
    ensure!(
        !path.is_empty()
            && path.len() <= PATH_LIMIT
            && !path.starts_with('/')
            && !path.starts_with('"')
            && !path.chars().any(char::is_control),
        "Unsupported path name: {path:?}"
    );
    ensure!(
        path.split('/').all(|part| {
            !part.is_empty() && part != "." && part != ".." && !part.eq_ignore_ascii_case(".git")
        }),
        "Path escapes the project root or enters Git metadata: {path:?}"
    );
    Ok(())
}

fn attempt_id(raw: &str) -> Result<i64> {
    raw.parse::<i64>()
        .ok()
        .filter(|id| *id > 0 && id.to_string() == raw)
        .context("Invalid headless attempt ID")
}

fn check_digest(raw: &str) -> Result<()> {
    ensure!(
        raw.len() == 64 && raw.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "Invalid reviewed diff digest"
    );
    Ok(())
}

async fn configured_filters(directory: &Path) -> Result<Vec<Vec<u8>>> {
    let filters = git::configured_filter_names(directory)
        .await
        .map_err(|error| anyhow::anyhow!("Could not inspect Git filters: {error:?}"))?;
    ensure!(
        filters.iter().all(|name| !name.contains(&b'=')),
        "Unsupported Git filter configuration. Nothing was applied."
    );
    Ok(filters)
}

/// True when status reports no change, staged, unstaged or untracked. Runs with
/// fsmonitor disabled and configured filter drivers neutralised.
async fn status_is_clean(directory: &Path) -> Result<bool> {
    let filters = configured_filters(directory).await?;
    let output = run(
        &mut git::hardened_status_command(directory, &filters),
        None,
        LIST_LIMIT,
    )
    .await?;
    Ok(output
        .split(|byte| *byte == 0)
        .all(|record| record.is_empty() || record.starts_with(b"# ")))
}

/// Refuses when a filter attribute applies to a patched path. Filters would run
/// on status or checkout, so the patch is not applied to such a path.
async fn refuse_filtered_paths(directory: &Path, paths: &[String]) -> Result<()> {
    let mut input = Vec::new();
    for path in paths {
        input.extend_from_slice(path.as_bytes());
        input.push(0);
    }
    let mut command = git::worktree_command(directory);
    command.args(["check-attr", "-z", "--stdin", "filter"]);
    let output = run(&mut command, Some(&input), LIST_LIMIT)
        .await
        .context("Could not inspect Git attributes. Nothing was applied.")?;
    let fields: Vec<&[u8]> = output.split(|byte| *byte == 0).collect();
    for record in fields.chunks(3) {
        if let [path, _attribute, value] = record {
            ensure!(
                matches!(*value, b"unspecified" | b"unset"),
                "A Git filter driver applies to {:?}. Nothing was applied.",
                String::from_utf8_lossy(path)
            );
        }
    }
    Ok(())
}

/// Applies or checks a patch in the project working tree without committing.
async fn apply_text(directory: &Path, patch: &str, check: bool) -> Result<()> {
    let mut command = git::worktree_command(directory);
    command.arg("apply");
    if check {
        command.arg("--check");
    }
    run(&mut command, Some(patch.as_bytes()), 0).await?;
    Ok(())
}

/// Paths named by the patch headers, validated like `check_patch`.
fn patch_paths(patch: &str) -> Result<Vec<String>> {
    let mut paths = Vec::new();
    for line in patch.lines() {
        if let Some(rest) = line.strip_prefix("diff --git a/") {
            ensure!(
                rest.len() >= 3 && (rest.len() - 3) % 2 == 0,
                "Unsupported patch header"
            );
            let size = (rest.len() - 3) / 2;
            ensure!(rest.is_char_boundary(size), "Unsupported patch header");
            let (path, tail) = rest.split_at(size);
            ensure!(tail == format!(" b/{path}"), "Unsupported patch header");
            validate_path(path)?;
            paths.push(path.to_owned());
        }
    }
    ensure!(!paths.is_empty(), "The patch names no files");
    Ok(paths)
}

/// Directories that do not exist yet and would be created by applying `paths`,
/// deepest first so they can be removed in order.
fn missing_directories(root: &Path, paths: &[String]) -> Vec<PathBuf> {
    let mut missing = BTreeSet::new();
    for path in paths {
        let parts: Vec<&str> = path.split('/').collect();
        let mut current = PathBuf::new();
        for part in &parts[..parts.len() - 1] {
            current.push(part);
            if std::fs::symlink_metadata(root.join(&current)).is_err() {
                missing.insert(current.clone());
            }
        }
    }
    let mut missing: Vec<PathBuf> = missing.into_iter().collect();
    missing.sort_by_key(|path| std::cmp::Reverse(path.components().count()));
    missing
}

/// Restores every patched path from the base commit, removes files the patch
/// added and the directories it created, then verifies the tree is clean again.
pub(super) async fn restore_base(
    directory: &Path,
    base: &str,
    paths: &[String],
    created: &[PathBuf],
) -> Result<()> {
    // Every step runs even when an earlier one fails, so the tree is restored as far
    // as possible; the failures are reported together.
    let mut failures = Vec::new();
    match snapshot::git_output(
        snapshot::snapshot_git(directory).args(["ls-tree", "-r", "-z", "--name-only", base]),
        LIST_LIMIT,
    )
    .await
    {
        Ok(listing) => {
            let in_base: BTreeSet<&[u8]> = listing.split(|byte| *byte == 0).collect();
            let mut restored = Vec::new();
            for path in paths {
                if in_base.contains(path.as_bytes()) {
                    restored.push(path.as_str());
                } else {
                    match tokio::fs::remove_file(directory.join(path)).await {
                        Ok(()) => {}
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                        Err(error) => failures
                            .push(format!("Remove a file the patch added ({path:?}): {error}")),
                    }
                }
            }
            if !restored.is_empty() {
                let mut command = git::worktree_command(directory);
                // `git restore` runs the post-checkout hook; rollback must run no
                // repository-configured command.
                command
                    .args(["-c", "core.hooksPath=/dev/null"])
                    .arg("--literal-pathspecs")
                    .args(["restore", "--source", base, "--worktree", "--"])
                    .args(&restored);
                if let Err(error) = run(&mut command, None, 0).await {
                    failures.push(format!(
                        "Restore patched paths from the base commit: {error:#}"
                    ));
                }
            }
        }
        Err(error) => failures.push(format!("List the base commit: {error:#}")),
    }
    for directory_path in created {
        // Only empty directories are removed; anything left is caught below.
        let _ = tokio::fs::remove_dir(directory.join(directory_path)).await;
    }
    match status_is_clean(directory).await {
        Ok(true) => {}
        Ok(false) => failures.push("The working tree is not clean after restoring the base".into()),
        Err(error) => failures.push(format!("Verify the working tree: {error:#}")),
    }
    ensure!(failures.is_empty(), "{}", failures.join("; "));
    Ok(())
}

/// Project path whose next apply fails after the forward write. Keyed by path
/// because attempt IDs repeat across the independent test databases.
#[cfg(test)]
pub(super) static APPLY_FAULT: std::sync::Mutex<BTreeSet<String>> =
    std::sync::Mutex::new(BTreeSet::new());

/// Fails once after the forward apply succeeds, to exercise restoration.
#[cfg(test)]
fn injected_failure(project: &str) -> Result<()> {
    let mut faults = APPLY_FAULT.lock().expect("Apply fault lock");
    if faults.remove(project) {
        anyhow::bail!("Injected failure after apply");
    }
    Ok(())
}

#[cfg(not(test))]
fn injected_failure(_project: &str) -> Result<()> {
    Ok(())
}

/// Project path whose restore reports failure after the restore step ran.
#[cfg(test)]
pub(super) static RESTORE_FAULT: std::sync::Mutex<BTreeSet<String>> =
    std::sync::Mutex::new(BTreeSet::new());

/// Fails once after the restore step, to drive a failed restore to `interrupted`.
#[cfg(test)]
fn injected_restore_failure(project: &str) -> Result<()> {
    let mut faults = RESTORE_FAULT.lock().expect("Restore fault lock");
    if faults.remove(project) {
        anyhow::bail!("Injected restore failure");
    }
    Ok(())
}

#[cfg(not(test))]
fn injected_restore_failure(_project: &str) -> Result<()> {
    Ok(())
}

impl App {
    /// Returns the stored patch of a successful attempt for review.
    pub async fn headless_patch(&self, project: &str, attempt: &str) -> Result<PatchView> {
        let attempt_id = attempt_id(attempt)?;
        let project = self.registered_project(project).await?;
        let record = self
            .store
            .headless_patch(project.id, attempt_id)
            .await?
            .context("No reviewable patch exists for this attempt")?;
        Ok(PatchView {
            attempt: record.attempt_id.to_string(),
            base: record.base,
            digest: record.digest,
            state: record.state,
            reason: record.reason,
            patch: record.patch,
        })
    }

    /// Applies the exact patch the user reviewed. `digest` must name the shown
    /// patch; the project must be clean at the recorded base; `git apply --check`
    /// runs before any write; failures restore the tree and keep the patch.
    pub async fn apply_headless_patch(
        &self,
        project: &str,
        attempt: &str,
        digest_text: &str,
    ) -> Result<()> {
        let attempt_id = attempt_id(attempt)?;
        check_digest(digest_text)?;
        let project = self.registered_project(project).await?;
        let _actions = self.headless.actions.lock().await;
        let record = self
            .store
            .headless_patch(project.id, attempt_id)
            .await?
            .context("No reviewable patch exists for this attempt")?;
        ensure!(
            record.state == "ready",
            "This patch is {} and cannot be applied",
            record.state
        );
        ensure!(
            record.digest == digest_text,
            "The reviewed diff no longer matches. Review the current diff before applying."
        );
        check_patch(&record.patch)?;
        ensure!(
            sha256_hex(record.patch.as_bytes()) == record.digest,
            "The stored patch does not match its digest. Nothing was applied."
        );
        let project_path = project.path.clone();
        let path = project_path.clone();
        let directory = tokio::task::spawn_blocking(move || -> Result<File> {
            Ok(open_canonical_directory(&revalidate(&path)?)?)
        })
        .await
        .context("Open project directory")??;
        let directory_path = descriptor_path(&directory);
        ensure!(
            snapshot::base(&directory_path).await? == record.base,
            "The project is not at the recorded base commit. Nothing was applied."
        );
        ensure!(
            status_is_clean(&directory_path).await?,
            "The project has uncommitted or untracked changes. Nothing was applied."
        );
        let paths = patch_paths(&record.patch)?;
        refuse_filtered_paths(&directory_path, &paths).await?;
        let created = missing_directories(&directory_path, &paths);
        apply_text(&directory_path, &record.patch, true)
            .await
            .context("The patch conflicts with the working tree. Nothing was applied and the patch is retained.")?;
        self.store
            .begin_headless_patch_apply(attempt_id, digest_text)
            .await?;
        let forward = async {
            apply_text(&directory_path, &record.patch, false).await?;
            injected_failure(&project_path)?;
            self.store.complete_headless_patch_apply(attempt_id).await
        };
        let Err(error) = forward.await else {
            return Ok(());
        };
        // A failed write can leave files removed or half-written, so restore from the base.
        let restored = restore_base(&directory_path, &record.base, &paths, &created)
            .await
            .and_then(|()| injected_restore_failure(&project_path));
        let reason = match restored {
            Ok(()) => format!("Apply failed and was rolled back: {error:#}"),
            Err(restore) => {
                let reason = format!(
                    "Apply failed and the working tree could not be verified as restored. Inspect it before retrying: {error:#}; restore: {restore:#}"
                );
                self.store
                    .interrupt_headless_patch_apply(attempt_id, &reason)
                    .await?;
                return Err(anyhow::anyhow!(reason));
            }
        };
        self.store
            .abort_headless_patch_apply(attempt_id, &reason)
            .await?;
        Err(anyhow::anyhow!(reason))
    }
}
