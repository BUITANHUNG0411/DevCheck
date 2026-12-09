use crate::git::git_command;
use anyhow::{Context, Result, ensure};
use std::{
    ffi::OsStr,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, BufReader},
    process::Command,
};

const TREE_LIMIT: usize = 2 * 1024 * 1024;
const FILE_LIMIT: usize = 8192;
const SNAPSHOT_LIMIT: usize = 128 * 1024 * 1024;

pub(super) async fn base(directory: &Path) -> Result<String> {
    let output = git_output(
        snapshot_git(directory).args(["rev-parse", "--verify", "HEAD^{commit}"]),
        65,
    )
    .await?;
    let base = std::str::from_utf8(&output)?.trim_end_matches('\n');
    ensure!(valid_oid(base), "Invalid Git base");
    Ok(base.into())
}

fn valid_oid(oid: &str) -> bool {
    matches!(oid.len(), 40 | 64) && oid.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub(super) fn snapshot_git(directory: &Path) -> Command {
    let mut command = git_command(directory);
    command.env("GIT_NO_REPLACE_OBJECTS", "1");
    command
}

pub(super) async fn git_output(command: &mut Command, limit: usize) -> Result<Vec<u8>> {
    let mut child = command.kill_on_drop(true).spawn().context("Start Git")?;
    let mut bytes = Vec::new();
    child
        .stdout
        .take()
        .context("Open Git output")?
        .take((limit + 1) as u64)
        .read_to_end(&mut bytes)
        .await?;
    ensure!(
        bytes.len() <= limit,
        "Git snapshot metadata exceeds its size limit"
    );
    ensure!(child.wait().await?.success(), "Could not read Git snapshot");
    Ok(bytes)
}

pub(super) struct Entry {
    path: PathBuf,
    oid: String,
    kind: EntryKind,
}

enum EntryKind {
    File(u32),
    Symlink,
    Gitlink,
}

pub(super) fn entry(record: &[u8]) -> Result<Entry> {
    let tab = record
        .iter()
        .position(|byte| *byte == b'\t')
        .context("Invalid Git tree entry")?;
    let header = &record[..tab];
    let path = &record[tab + 1..];
    ensure!(
        path.split(|byte| *byte == b'/').all(|part| {
            !part.is_empty() && part != b"." && part != b".." && !part.eq_ignore_ascii_case(b".git")
        }),
        "Unsafe Git snapshot path"
    );
    let mut header = std::str::from_utf8(header)?.split(' ');
    let kind = match (header.next(), header.next()) {
        (Some("100644"), Some("blob")) => EntryKind::File(0o644),
        (Some("100755"), Some("blob")) => EntryKind::File(0o755),
        (Some("120000"), Some("blob")) => EntryKind::Symlink,
        (Some("160000"), Some("commit")) => EntryKind::Gitlink,
        _ => anyhow::bail!("Unsupported Git tree entry"),
    };
    let oid = header
        .next()
        .filter(|oid| valid_oid(oid))
        .context("Invalid Git object ID")?;
    ensure!(header.next().is_none(), "Invalid Git tree entry");
    Ok(Entry {
        path: PathBuf::from(OsStr::from_bytes(path)),
        oid: oid.into(),
        kind,
    })
}

pub(super) async fn materialize(directory: &Path, base: &str, target: &Path) -> Result<()> {
    use std::{os::unix::fs::PermissionsExt, process::Stdio};
    use tokio::io::AsyncBufReadExt;

    ensure!(valid_oid(base), "Invalid Git base");
    let listing = git_output(
        snapshot_git(directory).args(["ls-tree", "-rz", "--full-tree", base]),
        TREE_LIMIT,
    )
    .await?;
    let mut entries = listing.split(|byte| *byte == 0).peekable();
    let mut entries = std::iter::from_fn(|| {
        let record = entries.next()?;
        if record.is_empty() && entries.peek().is_none() {
            return None;
        }
        Some(entry(record))
    });
    let mut git = snapshot_git(directory)
        .args(["cat-file", "--batch"])
        .stdin(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .context("Start Git blob reader")?;
    let mut input = git.stdin.take().context("Open Git input")?;
    let mut output = BufReader::new(git.stdout.take().context("Open Git output")?);
    let mut remaining = SNAPSHOT_LIMIT;
    let mut links = Vec::new();
    for result in entries.by_ref().take(FILE_LIMIT) {
        let Entry { path, oid, kind } = result?;
        let path = target.join(path);
        if matches!(kind, EntryKind::Gitlink) {
            tokio::fs::create_dir_all(&path).await?;
            continue;
        }
        tokio::fs::create_dir_all(path.parent().context("Invalid snapshot path")?).await?;
        input.write_all(format!("{oid}\n").as_bytes()).await?;
        let mut header = String::new();
        (&mut output).take(128).read_line(&mut header).await?;
        let prefix = format!("{oid} blob ");
        let size: usize = header
            .strip_prefix(&prefix)
            .and_then(|line| line.strip_suffix('\n'))
            .context("Invalid Git blob header")?
            .parse()?;
        ensure!(size <= remaining, "Git snapshot exceeds its size limit");
        remaining -= size;
        match kind {
            EntryKind::File(mode) => {
                let mut file = tokio::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(mode)
                    .open(&path)
                    .await?;
                let copied =
                    tokio::io::copy(&mut (&mut output).take(size as u64), &mut file).await?;
                ensure!(copied == size as u64, "Truncated Git blob");
                file.set_permissions(std::fs::Permissions::from_mode(mode))
                    .await?;
            }
            EntryKind::Symlink => {
                ensure!(size <= 4095, "Git symlink target exceeds its size limit");
                let mut link = vec![0; size];
                output.read_exact(&mut link).await?;
                links.push((path, PathBuf::from(OsStr::from_bytes(&link))));
            }
            EntryKind::Gitlink => unreachable!("Gitlinks have no snapshot blob"),
        }
        ensure!(output.read_u8().await? == b'\n', "Truncated Git blob");
    }
    ensure!(entries.next().is_none(), "Git snapshot has too many files");
    drop(input);
    ensure!(git.wait().await?.success(), "Read Git blobs");
    // Every parent directory already exists. A tracked link cannot redirect
    // materialization because it is installed only after directories and files.
    for (path, link) in links {
        tokio::fs::symlink(link, path).await?;
    }
    Ok(())
}

/// Where the project's Git objects live, so a patch can be staged against the
/// recorded base without ever writing into the project repository.
#[derive(Clone)]
pub(super) struct ObjectStore {
    pub(super) path: PathBuf,
    pub(super) format: &'static str,
}

pub(super) async fn object_store(directory: &Path) -> Result<ObjectStore> {
    let path = git_output(
        snapshot_git(directory).args([
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            "objects",
        ]),
        4096,
    )
    .await?;
    let path = path
        .strip_suffix(b"\n")
        .context("Invalid Git object directory")?;
    let path = PathBuf::from(OsStr::from_bytes(path));
    ensure!(path.is_absolute(), "Invalid Git object directory");
    let format = git_output(
        snapshot_git(directory).args(["rev-parse", "--show-object-format"]),
        16,
    )
    .await?;
    let format = match format.as_slice() {
        b"sha1\n" => "sha1",
        b"sha256\n" => "sha256",
        _ => anyhow::bail!("Unsupported Git object format"),
    };
    Ok(ObjectStore { path, format })
}
