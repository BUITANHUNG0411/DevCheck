use devdeck_core::{
    App,
    git::{GitChangeKind, GitHead, GitInspection, GitStatus},
};
use std::{
    ffi::OsStr,
    fs,
    os::unix::{ffi::OsStrExt, fs::PermissionsExt},
    path::Path,
    process::Command,
};

fn git(path: &Path, args: &[&str]) -> String {
    let output = Command::new("/usr/bin/git")
        .current_dir(path)
        .env_clear()
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "Fixture")
        .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
        .env("GIT_COMMITTER_NAME", "Fixture")
        .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid")
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().into()
}

fn init(path: &Path) {
    git(path, &["init", "--initial-branch=main", "--template="]);
}

fn stage(path: &Path, name: &str) {
    git(path, &["update-index", "--add", "--", name]);
}

fn snapshot(path: &Path, message: &str, parent: Option<&str>) -> String {
    let tree = git(path, &["write-tree"]);
    let mut args = vec!["commit-tree", &tree, "-m", message];
    if let Some(parent) = parent {
        args.extend(["-p", parent]);
    }
    git(path, &args)
}

async fn project(app: &App, path: &Path) -> String {
    app.register_project(path.to_str().unwrap())
        .await
        .unwrap()
        .id
}

async fn status(app: &App, id: &str) -> GitStatus {
    let result = app.project_git_status(id).await.unwrap();
    let GitInspection::Ready { status } = result else {
        panic!("{result:?}");
    };
    status
}

#[tokio::test]
async fn reports_unborn_detached_head_literal_detached_branch_and_divergence() {
    let root = tempfile::tempdir().unwrap();
    let app = App::open(&root.path().join("data")).await.unwrap();
    let repo = root.path().join("repo");
    fs::create_dir(&repo).unwrap();
    init(&repo);
    let id = project(&app, &repo).await;

    let unborn = status(&app, &id).await;
    assert_eq!(
        unborn.head,
        GitHead::Unborn {
            branch: "main".into()
        }
    );
    assert!(unborn.upstream.is_none());
    assert!(unborn.changes.is_empty());

    let base = snapshot(&repo, "base", None);
    let local = snapshot(&repo, "local", Some(&base));
    let upstream = snapshot(&repo, "upstream", Some(&base));
    git(&repo, &["update-ref", "refs/heads/main", &local]);
    assert!(status(&app, &id).await.upstream.is_none());
    git(
        &repo,
        &["update-ref", "refs/remotes/origin/upstream", &upstream],
    );
    git(
        &repo,
        &[
            "config",
            "remote.origin.fetch",
            "+refs/heads/*:refs/remotes/origin/*",
        ],
    );
    git(&repo, &["config", "branch.main.remote", "origin"]);
    git(
        &repo,
        &["config", "branch.main.merge", "refs/heads/upstream"],
    );
    let result = status(&app, &id).await;
    assert_eq!(
        result.head,
        GitHead::Branch {
            branch: "main".into()
        }
    );
    let divergence = result.upstream.unwrap();
    assert_eq!(divergence.branch, "origin/upstream");
    assert_eq!((divergence.ahead, divergence.behind), (Some(1), Some(1)));

    git(&repo, &["update-ref", "refs/heads/(detached)", &base]);
    git(&repo, &["symbolic-ref", "HEAD", "refs/heads/(detached)"]);
    assert_eq!(
        status(&app, &id).await.head,
        GitHead::Branch {
            branch: "(detached)".into()
        }
    );

    git(&repo, &["update-ref", "--no-deref", "HEAD", &base]);
    let detached = status(&app, &id).await;
    assert_eq!(detached.head, GitHead::Detached { commit: base });
    assert!(detached.upstream.is_none());
    app.close().await.unwrap();
}

#[tokio::test]
async fn classifies_dirty_entries_and_preserves_nul_delimited_filename_bytes() {
    let root = tempfile::tempdir().unwrap();
    let app = App::open(&root.path().join("data")).await.unwrap();
    let repo = root.path().join("repo");
    fs::create_dir(&repo).unwrap();
    init(&repo);
    for name in ["modify", "delete", "source name\n", "conflict"] {
        fs::write(repo.join(name), name).unwrap();
        stage(&repo, name);
    }
    let base = snapshot(&repo, "base", None);
    git(&repo, &["update-ref", "refs/heads/main", &base]);

    fs::write(repo.join("modify"), "staged contents").unwrap();
    stage(&repo, "modify");
    fs::write(repo.join("modify"), "unstaged contents, different length").unwrap();
    fs::remove_file(repo.join("delete")).unwrap();
    let destination = "-renamed\nfile";
    fs::rename(repo.join("source name\n"), repo.join(destination)).unwrap();
    stage(&repo, destination);
    git(
        &repo,
        &["update-index", "--force-remove", "--", "source name\n"],
    );
    let unusual = b"-untracked file\n\xff";
    fs::write(repo.join(OsStr::from_bytes(unusual)), "").unwrap();

    let blob = git(&repo, &["rev-parse", "HEAD:conflict"]);
    let input = format!(
        "0 {}\tconflict\n100644 {blob} 1\tconflict\n100644 {blob} 2\tconflict\n100644 {blob} 3\tconflict\n",
        "0".repeat(blob.len())
    );
    let mut command = Command::new("/usr/bin/git")
        .current_dir(&repo)
        .env_clear()
        .args(["update-index", "--index-info"])
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    std::io::Write::write_all(&mut command.stdin.take().unwrap(), input.as_bytes()).unwrap();
    assert!(command.wait().unwrap().success());

    let result = status(&app, &project(&app, &repo).await).await;
    let change = |path: &[u8]| {
        result
            .changes
            .iter()
            .find(|change| change.path == path)
            .unwrap()
    };
    assert_eq!(result.changes.len(), 5);
    assert_eq!(change(b"modify").code, "MM");
    assert_eq!(change(b"delete").code, ".D");
    assert_eq!(change(b"conflict").code, "UU");
    assert_eq!(change(b"conflict").kind, GitChangeKind::Conflicted);
    assert_eq!(change(unusual).code, "??");
    assert_eq!(change(unusual).kind, GitChangeKind::Untracked);
    let rename = change(destination.as_bytes());
    assert_eq!(rename.code, "R.");
    assert_eq!(
        rename.original_path.as_deref(),
        Some(b"source name\n".as_slice())
    );
    app.close().await.unwrap();
}

#[tokio::test]
async fn reports_output_limit_for_a_large_working_tree() {
    let root = tempfile::tempdir().unwrap();
    let app = App::open(&root.path().join("data")).await.unwrap();
    let repo = root.path().join("repo");
    fs::create_dir(&repo).unwrap();
    init(&repo);
    let prefix = "f".repeat(245);
    for i in 0..1100 {
        fs::write(repo.join(format!("{prefix}{i}")), "").unwrap();
    }
    let id = project(&app, &repo).await;
    assert_eq!(
        app.project_git_status(&id).await.unwrap(),
        GitInspection::OutputLimit
    );
    app.close().await.unwrap();
}

#[tokio::test]
async fn reports_timeout_when_git_blocks_opening_the_index() {
    let root = tempfile::tempdir().unwrap();
    let app = App::open(&root.path().join("data")).await.unwrap();
    let repo = root.path().join("repo");
    fs::create_dir(&repo).unwrap();
    init(&repo);
    assert!(
        Command::new("/usr/bin/mkfifo")
            .arg(repo.join(".git/index"))
            .status()
            .unwrap()
            .success()
    );
    let id = project(&app, &repo).await;
    let outcome = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        app.project_git_status(&id),
    )
    .await
    .expect("inspection must finish before the outer deadline")
    .unwrap();
    assert_eq!(outcome, GitInspection::TimedOut);
    app.close().await.unwrap();
}

#[tokio::test]
async fn distinguishes_non_repositories_stale_paths_and_invalid_ids() {
    let root = tempfile::tempdir().unwrap();
    let app = App::open(&root.path().join("data")).await.unwrap();
    let plain = root.path().join("directory");
    fs::create_dir(&plain).unwrap();
    let id = project(&app, &plain).await;
    assert_eq!(
        app.project_git_status(&id).await.unwrap(),
        GitInspection::NotRepository
    );
    fs::remove_dir(&plain).unwrap();
    std::os::unix::fs::symlink(root.path(), &plain).unwrap();
    assert_eq!(
        app.project_git_status(&id).await.unwrap(),
        GitInspection::DirectoryUnavailable
    );
    assert!(app.project_git_status("../directory").await.is_err());
    assert!(app.project_git_status("9223372036854775807").await.is_err());
    app.close().await.unwrap();
}

fn configure_helpers(repo: &Path, required: bool) {
    // Cover filters defined in both sources of repository attributes.
    let attributes = "clean filter=fixture.clean\nprocess filter=fixture.process\n";
    fs::write(repo.join(".gitattributes"), attributes).unwrap();
    let info = Path::new(&git(repo, &["rev-parse", "--absolute-git-dir"])).join("info");
    fs::create_dir_all(&info).unwrap();
    fs::write(info.join("attributes"), attributes).unwrap();
    for name in ["clean", "process"] {
        fs::write(repo.join(name), "before").unwrap();
        stage(repo, name);
        // A size change would let Git report this path without hashing it.
        fs::write(repo.join(name), "after!").unwrap();
    }
    for (key, marker) in [
        ("filter.fixture.clean.clean", "clean-ran"),
        ("filter.fixture.process.process", "process-ran"),
        ("core.fsmonitor", "monitor-ran"),
    ] {
        let command = format!("./{}", marker.replace("-ran", "-helper"));
        let script = repo.join(&command);
        fs::write(&script, format!("#!/bin/sh\ntouch {marker}\nexit 1\n")).unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
        git(repo, &["config", key, &command]);
    }
    if required {
        for key in [
            "filter.fixture.clean.required",
            "filter.fixture.process.required",
        ] {
            git(repo, &["config", key, "true"]);
        }
    }
}

#[tokio::test]
async fn crlf_worktree_matches_lf_index_after_stat_cache_invalidation() {
    let root = tempfile::tempdir().unwrap();
    let repo = root.path().join("repo");
    fs::create_dir(&repo).unwrap();
    init(&repo);
    fs::write(repo.join(".gitattributes"), "*.txt text eol=crlf\n").unwrap();
    let file = repo.join("file.txt");
    fs::write(&file, b"line\r\n").unwrap();
    stage(&repo, ".gitattributes");
    stage(&repo, "file.txt");
    let base = snapshot(&repo, "base", None);
    git(&repo, &["update-ref", "refs/heads/main", &base]);
    assert_eq!(
        git(&repo, &["ls-files", "--eol", "--", "file.txt"])
            .split_whitespace()
            .next(),
        Some("i/lf")
    );
    // Invalidate the stat cache while keeping the size unchanged. Git can then
    // compare the normalized contents against the index blob.
    let file = fs::File::open(file).unwrap();
    let modified = file.metadata().unwrap().modified().unwrap();
    file.set_modified(modified + std::time::Duration::from_secs(60))
        .unwrap();
    assert_eq!(
        git(&repo, &["--no-optional-locks", "status", "--porcelain=v2"]),
        ""
    );

    let app = App::open(&root.path().join("data")).await.unwrap();
    let id = project(&app, &repo).await;
    assert!(status(&app, &id).await.changes.is_empty());
    app.close().await.unwrap();
}

fn assert_no_helpers_ran(repo: &Path) {
    for marker in ["clean-ran", "process-ran", "monitor-ran"] {
        assert!(!repo.join(marker).exists(), "{marker} was created");
    }
}

async fn assert_read_only_without_helpers(required: bool) {
    let root = tempfile::tempdir().unwrap();
    let app = App::open(&root.path().join("data")).await.unwrap();
    let repo = root.path().join("repo");
    fs::create_dir(&repo).unwrap();
    init(&repo);
    configure_helpers(&repo, required);

    let index = repo.join(".git/index");
    let before = (
        fs::read(&index).unwrap(),
        fs::metadata(&index).unwrap().modified().unwrap(),
    );
    let lock = repo.join(".git/index.lock");
    fs::write(&lock, b"held by another process").unwrap();
    let result = status(&app, &project(&app, &repo).await).await;
    for path in [b"clean".as_slice(), b"process"] {
        assert!(
            result
                .changes
                .iter()
                .any(|change| change.path == path && change.code == "AM")
        );
    }
    assert_no_helpers_ran(&repo);
    assert_eq!(fs::read(lock).unwrap(), b"held by another process");
    assert_eq!(
        before,
        (
            fs::read(&index).unwrap(),
            fs::metadata(&index).unwrap().modified().unwrap()
        )
    );
    app.close().await.unwrap();
}

#[tokio::test]
async fn inspection_leaves_the_index_unchanged_and_blocks_configured_helpers() {
    assert_read_only_without_helpers(false).await;
}

#[tokio::test]
async fn inspection_succeeds_with_required_filters_without_running_helpers() {
    assert_read_only_without_helpers(true).await;
}

#[tokio::test]
async fn unchanged_gitlink_reports_dirty_submodule_without_running_helpers() {
    let root = tempfile::tempdir().unwrap();
    let app = App::open(&root.path().join("data")).await.unwrap();
    let repo = root.path().join("repo");
    let sub = repo.join("sub module");
    fs::create_dir_all(&sub).unwrap();
    init(&repo);
    let modules = repo.join(".git/modules");
    fs::create_dir(&modules).unwrap();
    git(
        &sub,
        &[
            "init",
            "--initial-branch=main",
            "--template=",
            "--separate-git-dir",
            modules.join("sub").to_str().unwrap(),
        ],
    );
    for name in ["clean", "process"] {
        fs::write(sub.join(name), "before").unwrap();
        stage(&sub, name);
    }
    let commit = snapshot(&sub, "submodule base", None);
    git(&sub, &["update-ref", "refs/heads/main", &commit]);
    fs::write(
        repo.join(".gitmodules"),
        "[submodule \"sub\"]\n\tpath = sub module\n\turl = ./sub module\n",
    )
    .unwrap();
    stage(&repo, ".gitmodules");
    git(
        &repo,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            "160000",
            &commit,
            "sub module",
        ],
    );
    let base = snapshot(&repo, "parent base", None);
    git(&repo, &["update-ref", "refs/heads/main", &base]);
    let id = project(&app, &repo).await;
    assert!(status(&app, &id).await.changes.is_empty());

    fs::write(sub.join("untracked"), "only an untracked file").unwrap();
    let result = status(&app, &id).await;
    assert_eq!(result.changes.len(), 1);
    assert_eq!(result.changes[0].path, b"sub module");
    assert_eq!(result.changes[0].code, ".M");
    fs::remove_file(sub.join("untracked")).unwrap();

    configure_helpers(&sub, true);
    let result = status(&app, &id).await;
    assert_eq!(result.changes.len(), 1);
    assert_eq!(result.changes[0].path, b"sub module");
    assert_eq!(result.changes[0].code, ".M");
    assert_no_helpers_ran(&sub);
    app.close().await.unwrap();
}
