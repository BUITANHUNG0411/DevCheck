use super::*;
use crate::headless::{patch, sandbox, snapshot};
use std::time::Duration;
use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf};

/// Derives a patch from a host-side snapshot and records it as a succeeded attempt.
async fn record(
    app: &App,
    project: i64,
    repo: &Path,
    base: &str,
    change: impl FnOnce(&Path),
) -> i64 {
    let scratch = tempfile::tempdir().unwrap();
    let source = scratch.path().join("source");
    snapshot::materialize(repo, base, &source).await.unwrap();
    change(&source);
    let objects = snapshot::object_store(repo).await.unwrap();
    let derived = patch::derive(&source, base, &objects, &scratch.path().join("patch")).await;
    let attempt = app
        .store
        .start_headless(project, "codex", base)
        .await
        .unwrap();
    app.store
        .finish_headless(attempt, "succeeded")
        .await
        .unwrap();
    app.store
        .record_headless_patch(
            attempt,
            &derived.base,
            &derived.digest,
            &derived.patch,
            derived.rejected.as_deref(),
        )
        .await
        .unwrap();
    attempt
}

async fn stored(app: &App, project: i64, attempt: i64) -> devdeck_persistence::HeadlessPatch {
    app.store
        .headless_patch(project, attempt)
        .await
        .unwrap()
        .unwrap()
}

async fn head(repo: &Path) -> String {
    snapshot::base(repo).await.unwrap()
}

fn derivation_error(record: &devdeck_persistence::HeadlessPatch) -> String {
    assert_eq!(record.state, "rejected");
    assert!(record.patch.is_empty());
    record.reason.clone()
}

#[tokio::test]
async fn headless_patch_derivation_rejects_deletions_binary_symlink_and_mode_changes() {
    let TestApp {
        root: _root,
        repo,
        app,
        project,
    } = test_app().await;
    let pid: i64 = project.parse().unwrap();
    let base = head(&repo).await;

    let modified = record(&app, pid, &repo, &base, |source| {
        fs::write(source.join("tracked"), "changed").unwrap();
    })
    .await;
    let stored_patch = stored(&app, pid, modified).await;
    assert_eq!(stored_patch.state, "ready", "{}", stored_patch.reason);
    assert!(stored_patch.patch.contains("+changed"));
    assert_eq!(stored_patch.digest.len(), 64);

    let deleted = record(&app, pid, &repo, &base, |source| {
        fs::remove_file(source.join("tracked")).unwrap();
    })
    .await;
    assert!(derivation_error(&stored(&app, pid, deleted).await).contains("Deleting files"));

    let binary = record(&app, pid, &repo, &base, |source| {
        fs::write(source.join("blob.bin"), [0u8, 159, 146, 150]).unwrap();
    })
    .await;
    assert!(derivation_error(&stored(&app, pid, binary).await).contains("Binary files"));

    let new_link = record(&app, pid, &repo, &base, |source| {
        std::os::unix::fs::symlink("tracked", source.join("newlink")).unwrap();
    })
    .await;
    assert!(derivation_error(&stored(&app, pid, new_link).await).contains("Symlink changes"));

    let link_replaced = record(&app, pid, &repo, &base, |source| {
        fs::remove_file(source.join("link")).unwrap();
        fs::write(source.join("link"), "committed").unwrap();
    })
    .await;
    assert!(derivation_error(&stored(&app, pid, link_replaced).await).contains("Symlink changes"));

    let mode = record(&app, pid, &repo, &base, |source| {
        fs::set_permissions(source.join("tracked"), fs::Permissions::from_mode(0o755)).unwrap();
    })
    .await;
    assert!(derivation_error(&stored(&app, pid, mode).await).contains("Mode changes"));

    let metadata = record(&app, pid, &repo, &base, |source| {
        fs::write(source.join("tracked"), "changed").unwrap();
        fs::create_dir(source.join(".git")).unwrap();
    })
    .await;
    assert!(derivation_error(&stored(&app, pid, metadata).await).contains("Git metadata"));

    let unchanged = record(&app, pid, &repo, &base, |_| {}).await;
    assert!(derivation_error(&stored(&app, pid, unchanged).await).contains("no changes"));
    // The project itself was never written by derivation.
    assert_eq!(
        fs::read_to_string(repo.join("tracked")).unwrap(),
        "committed"
    );
    app.close().await.unwrap();
}

#[test]
fn headless_patch_validation_rejects_path_escapes_and_git_metadata() {
    let escape = "diff --git a/../outside b/../outside\n--- /dev/null\n+++ b/../outside\n@@ -0,0 +1 @@\n+x\n";
    let absolute = "diff --git a//etc/x b//etc/x\n--- /dev/null\n+++ b//etc/x\n@@ -0,0 +1 @@\n+x\n";
    let metadata = "diff --git a/.git/config b/.git/config\n--- a/.git/config\n+++ b/.git/config\n@@ -1 +1 @@\n-a\n+b\n";
    let mismatch = "diff --git a/ok b/other\n--- a/ok\n+++ b/other\n@@ -1 +1 @@\n-a\n+b\n";
    let valid = "diff --git a/ok b/ok\nindex 1111111..2222222 100644\n--- a/ok\n+++ b/ok\n@@ -1 +1 @@\n-a\n+b\n";
    for patch in [escape, absolute, metadata, mismatch] {
        assert!(patch::check_patch(patch).is_err(), "{patch}");
    }
    patch::check_patch(valid).unwrap();
    assert!(patch::check_patch("diff --git a/ü b/ü\n").is_ok());
    assert!(patch::check_patch("diff --git a/\u{e9}\u{e9}\u{e9}x b/x\n").is_err());
}

/// BL-077: old-style (non-git) sections cannot precede or follow a git section,
/// and `---`/`+++` paths must name the section's own path.
#[test]
fn headless_patch_validation_refuses_mixed_formats_and_mismatched_header_paths() {
    let valid = "diff --git a/ok b/ok\nindex 1111111..2222222 100644\n--- a/ok\n+++ b/ok\n@@ -1 +1 @@\n-a\n+b\n";
    // Old-style section that would create .gitattributes, placed before a valid git section.
    let old_style_first = format!(
        "--- a/.gitattributes\n+++ b/.gitattributes\n@@ -0,0 +1 @@\n+tracked filter=evil\n{valid}"
    );
    let header_only_first = format!("index 1111111..2222222\n{valid}");
    // Old-style section after a finished hunk of a git section.
    let old_style_after_hunk = format!(
        "{valid}--- a/.gitattributes\n+++ b/.gitattributes\n@@ -0,0 +1 @@\n+tracked filter=evil\n"
    );
    let mismatched_new = "diff --git a/ok b/ok\n--- a/ok\n+++ b/other\n@@ -1 +1 @@\n-a\n+b\n";
    let mismatched_old = "diff --git a/ok b/ok\n--- a/other\n+++ b/ok\n@@ -1 +1 @@\n-a\n+b\n";
    let dev_null_plus = "diff --git a/ok b/ok\n--- a/ok\n+++ /dev/null\n@@ -1 +0,0 @@\n-a\n";
    for patch in [
        old_style_first.as_str(),
        header_only_first.as_str(),
        old_style_after_hunk.as_str(),
        mismatched_new,
        mismatched_old,
        dev_null_plus,
    ] {
        assert!(patch::check_patch(patch).is_err(), "{patch}");
    }
}

#[test]
fn headless_patch_validation_accepts_new_files_and_hunk_content_that_looks_like_headers() {
    // New file: `--- /dev/null` is allowed, `+++` must name the section path.
    let new_file = "diff --git a/new b/new\nnew file mode 100644\nindex 0000000..1111111\n--- /dev/null\n+++ b/new\n@@ -0,0 +1 @@\n+x\n";
    patch::check_patch(new_file).unwrap();
    // Multi-hunk modification whose removed lines start with "--" and "\ No newline" marker.
    let multi_hunk = "diff --git a/ok b/ok\nindex 1111111..2222222 100644\n--- a/ok\n+++ b/ok\n@@ -1,2 +1,2 @@\n--- a/x\n+new\n context\n@@ -10 +10 @@\n---foo\n+bar\n\\ No newline at end of file\n";
    patch::check_patch(multi_hunk).unwrap();
}

#[tokio::test]
async fn headless_apply_rejects_paths_outside_the_project_root() {
    let TestApp {
        root: _root,
        repo,
        app,
        project,
    } = test_app().await;
    let pid: i64 = project.parse().unwrap();
    let base = head(&repo).await;
    let escape: PathBuf = repo.join("..").join("escaped");
    let crafted = "diff --git a/../escaped b/../escaped\nnew file mode 100644\nindex 0000000..1111111\n--- /dev/null\n+++ b/../escaped\n@@ -0,0 +1 @@\n+x\n";
    let attempt = app.store.start_headless(pid, "codex", &base).await.unwrap();
    app.store
        .finish_headless(attempt, "succeeded")
        .await
        .unwrap();
    let digest = "a".repeat(64);
    app.store
        .record_headless_patch(attempt, &base, &digest, crafted, None)
        .await
        .unwrap();
    let error = app
        .apply_headless_patch(&project, &attempt.to_string(), &digest)
        .await
        .unwrap_err();
    assert!(format!("{error:#}").contains("escapes the project root"));
    assert!(!escape.exists());
    assert_eq!(stored(&app, pid, attempt).await.state, "ready");
    app.close().await.unwrap();
}

#[tokio::test]
async fn headless_apply_requires_a_clean_base_and_leaves_the_tree_unchanged() {
    let TestApp {
        root: _root,
        repo,
        app,
        project,
    } = test_app().await;
    let pid: i64 = project.parse().unwrap();
    let base = head(&repo).await;
    let attempt = record(&app, pid, &repo, &base, |source| {
        fs::write(source.join("tracked"), "changed").unwrap();
    })
    .await;
    let digest = stored(&app, pid, attempt).await.digest;

    fs::write(repo.join("untracked"), "user work").unwrap();
    let error = app
        .apply_headless_patch(&project, &attempt.to_string(), &digest)
        .await
        .unwrap_err();
    assert!(format!("{error:#}").contains("Nothing was applied"));
    assert_eq!(
        fs::read_to_string(repo.join("tracked")).unwrap(),
        "committed"
    );
    assert_eq!(
        fs::read_to_string(repo.join("untracked")).unwrap(),
        "user work"
    );
    assert_eq!(stored(&app, pid, attempt).await.state, "ready");
    fs::remove_file(repo.join("untracked")).unwrap();

    git(&repo, &["commit", "--allow-empty", "-q", "-m", "moved"]);
    let error = app
        .apply_headless_patch(&project, &attempt.to_string(), &digest)
        .await
        .unwrap_err();
    assert!(format!("{error:#}").contains("recorded base"));
    assert_eq!(
        fs::read_to_string(repo.join("tracked")).unwrap(),
        "committed"
    );
    assert_eq!(stored(&app, pid, attempt).await.state, "ready");
    app.close().await.unwrap();
}

#[tokio::test]
async fn headless_apply_requires_the_reviewed_digest() {
    let TestApp {
        root: _root,
        repo,
        app,
        project,
    } = test_app().await;
    let pid: i64 = project.parse().unwrap();
    let base = head(&repo).await;
    let attempt = record(&app, pid, &repo, &base, |source| {
        fs::write(source.join("tracked"), "changed").unwrap();
    })
    .await;
    let reviewed = stored(&app, pid, attempt).await.digest;
    let other = "b".repeat(64);
    assert!(
        app.apply_headless_patch(&project, &attempt.to_string(), &other)
            .await
            .is_err()
    );
    assert!(
        app.apply_headless_patch(&project, &attempt.to_string(), "not-a-digest")
            .await
            .is_err()
    );
    assert_eq!(
        fs::read_to_string(repo.join("tracked")).unwrap(),
        "committed"
    );
    assert_eq!(stored(&app, pid, attempt).await.state, "ready");

    app.apply_headless_patch(&project, &attempt.to_string(), &reviewed)
        .await
        .unwrap();
    assert_eq!(fs::read_to_string(repo.join("tracked")).unwrap(), "changed");
    assert_eq!(stored(&app, pid, attempt).await.state, "applied");
    // The reviewed patch is single-use: a second apply finds it already applied.
    assert!(
        app.apply_headless_patch(&project, &attempt.to_string(), &reviewed)
            .await
            .is_err()
    );
    app.close().await.unwrap();
}

#[tokio::test]
async fn headless_apply_conflict_applies_nothing_and_retains_the_patch() {
    let TestApp {
        root: _root,
        repo,
        app,
        project,
    } = test_app().await;
    let pid: i64 = project.parse().unwrap();
    let base = head(&repo).await;
    let crafted = "diff --git a/tracked b/tracked\nindex 1111111..2222222 100644\n--- a/tracked\n+++ b/tracked\n@@ -1 +1 @@\n-not the content\n+changed\n";
    let attempt = app.store.start_headless(pid, "codex", &base).await.unwrap();
    app.store
        .finish_headless(attempt, "succeeded")
        .await
        .unwrap();
    let digest = patch::sha256_hex(crafted.as_bytes());
    app.store
        .record_headless_patch(attempt, &base, &digest, crafted, None)
        .await
        .unwrap();
    let error = app
        .apply_headless_patch(&project, &attempt.to_string(), &digest)
        .await
        .unwrap_err();
    assert!(format!("{error:#}").contains("conflicts"));
    assert_eq!(
        fs::read_to_string(repo.join("tracked")).unwrap(),
        "committed"
    );
    let retained = stored(&app, pid, attempt).await;
    assert_eq!(retained.state, "ready");
    assert_eq!(retained.patch, crafted);
    app.close().await.unwrap();
}

#[tokio::test]
async fn headless_apply_failure_restores_the_tree_and_never_commits() {
    let TestApp {
        root: _root,
        repo,
        app,
        project,
    } = test_app().await;
    let pid: i64 = project.parse().unwrap();
    let base = head(&repo).await;
    let attempt = record(&app, pid, &repo, &base, |source| {
        fs::write(source.join("tracked"), "changed").unwrap();
        fs::write(source.join("extra"), "new file").unwrap();
    })
    .await;
    let digest = stored(&app, pid, attempt).await.digest;

    patch::APPLY_FAULT
        .lock()
        .unwrap()
        .insert(repo.to_str().unwrap().to_owned());
    let error = app
        .apply_headless_patch(&project, &attempt.to_string(), &digest)
        .await
        .unwrap_err();
    assert!(format!("{error:#}").contains("rolled back"));
    assert_eq!(
        fs::read_to_string(repo.join("tracked")).unwrap(),
        "committed"
    );
    assert!(!repo.join("extra").exists());
    let after_failure = stored(&app, pid, attempt).await;
    assert_eq!(after_failure.state, "ready");
    assert_eq!(head(&repo).await, base);

    app.apply_headless_patch(&project, &attempt.to_string(), &digest)
        .await
        .unwrap();
    assert_eq!(fs::read_to_string(repo.join("tracked")).unwrap(), "changed");
    assert_eq!(fs::read_to_string(repo.join("extra")).unwrap(), "new file");
    // Applying never creates a commit; the change stays uncommitted.
    assert_eq!(head(&repo).await, base);
    app.close().await.unwrap();
}

/// Runs a fake provider through the real sandbox and returns the attempt ID.
async fn run_provider(app: &App, project: &str, python: String) -> String {
    let approval = app
        .prepare_headless_with(project, AiProvider::Codex, fake(python))
        .await
        .unwrap();
    app.approve_headless(&approval.token, "synthetic prompt".into())
        .await
        .unwrap();
    let outcome = state(app, project).await;
    assert_eq!(outcome, "succeeded", "provider attempt should succeed");
    app.headless_attempts(project).await.unwrap()[0].id.clone()
}

#[tokio::test]
async fn headless_sandbox_export_produces_reviewed_patch_and_applies_it() {
    let TestApp {
        root: _root,
        repo,
        app,
        project,
        ..
    } = test_app().await;
    let script = format!(
        r#"
import sys
sys.stdin.read()
open('tracked', 'w').write('changed by provider')
open('added.txt', 'w').write('new text\n')
print({success:?}, end='', flush=True)
"#,
        success = success()
    );
    let attempt = run_provider(&app, &project, script).await;
    let view = app.headless_patch(&project, &attempt).await.unwrap();
    assert_eq!(view.state, "ready", "{}", view.reason);
    assert!(view.patch.contains("+changed by provider"));
    assert!(view.patch.contains("added.txt"));
    assert_eq!(view.digest.len(), 64);
    // The provider's edits never reached the project before review.
    assert_eq!(
        fs::read_to_string(repo.join("tracked")).unwrap(),
        "committed"
    );
    app.apply_headless_patch(&project, &attempt, &view.digest)
        .await
        .unwrap();
    assert_eq!(
        fs::read_to_string(repo.join("added.txt")).unwrap(),
        "new text\n"
    );
    app.close().await.unwrap();
}

#[tokio::test]
async fn headless_sandbox_export_rejects_deletion_and_symlink_with_reasons() {
    let TestApp {
        root: _root,
        app,
        project,
        ..
    } = test_app().await;
    let script = format!(
        r#"
import os, sys
sys.stdin.read()
os.remove('tracked')
os.symlink('tracked', 'newlink')
print({success:?}, end='', flush=True)
"#,
        success = success()
    );
    let attempt = run_provider(&app, &project, script).await;
    let view = app.headless_patch(&project, &attempt).await.unwrap();
    assert_eq!(view.state, "rejected");
    assert!(view.patch.is_empty());
    assert!(
        view.reason.contains("deletion is not supported"),
        "{}",
        view.reason
    );
    assert!(view.reason.contains("symlink change"), "{}", view.reason);
    assert!(
        app.apply_headless_patch(&project, &attempt, &"d".repeat(64))
            .await
            .is_err()
    );
    app.close().await.unwrap();
}

#[tokio::test]
async fn headless_sandbox_export_enforces_the_size_bound() {
    let TestApp {
        root: _root,
        app,
        project,
        ..
    } = test_app().await;
    let script = format!(
        r#"
import sys
sys.stdin.read()
open('first.txt', 'w').write('a' * (600 * 1024))
open('second.txt', 'w').write('b' * (600 * 1024))
print({success:?}, end='', flush=True)
"#,
        success = success()
    );
    let attempt = run_provider(&app, &project, script).await;
    let view = app.headless_patch(&project, &attempt).await.unwrap();
    assert_eq!(view.state, "rejected");
    assert!(view.reason.contains("1 MiB"), "{}", view.reason);
    app.close().await.unwrap();
}

#[tokio::test]
async fn headless_sandbox_export_ignores_forged_output_and_failed_runs_export_nothing() {
    let TestApp {
        root: _root,
        app,
        project,
        ..
    } = test_app().await;
    let forged = format!(
        r#"
import sys
sys.stdin.read()
sys.stderr.write('{{"files": {{"tracked": "forged"}}, "rejected": []}}')
sys.stderr.flush()
print({success:?}, end='', flush=True)
"#,
        success = success()
    );
    let attempt = run_provider(&app, &project, forged).await;
    // The forged stderr never reaches the export pipe, so no changes are reported.
    let view = app.headless_patch(&project, &attempt).await.unwrap();
    assert_eq!(view.state, "rejected");
    assert!(view.reason.contains("no changes"), "{}", view.reason);

    let failing =
        "import sys; sys.stdin.read(); open('tracked', 'w').write('x'); raise SystemExit(3)"
            .to_owned();
    let approval = app
        .prepare_headless_with(&project, AiProvider::Codex, fake(failing))
        .await
        .unwrap();
    app.approve_headless(&approval.token, "synthetic prompt".into())
        .await
        .unwrap();
    assert_ne!(state(&app, &project).await, "succeeded");
    let failed = app.headless_attempts(&project).await.unwrap()[0].id.clone();
    assert!(app.headless_patch(&project, &failed).await.is_err());
    app.close().await.unwrap();
}

/// Runs a read-only Git query in the fixture and returns its standard output.
fn git_text(repo: &Path, args: &[&str]) -> String {
    let output = Command::new("/usr/bin/git")
        .current_dir(repo)
        .env_clear()
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success());
    String::from_utf8(output.stdout).unwrap()
}

#[tokio::test]
async fn headless_apply_restores_the_base_after_a_mid_apply_failure() {
    let TestApp {
        root: _root,
        repo,
        app,
        project,
        ..
    } = test_app().await;
    let pid: i64 = project.parse().unwrap();
    let base = head(&repo).await;
    // Git applies in path order: made/a.txt creates a directory, tracked is
    // modified, then zz/new.txt fails because its existing directory is read-only.
    let attempt = record(&app, pid, &repo, &base, |source| {
        fs::create_dir(source.join("made")).unwrap();
        fs::write(source.join("made/a.txt"), "made").unwrap();
        fs::write(source.join("tracked"), "changed").unwrap();
        fs::create_dir(source.join("zz")).unwrap();
        fs::write(source.join("zz/new.txt"), "blocked").unwrap();
    })
    .await;
    let stored_patch = stored(&app, pid, attempt).await;
    assert_eq!(stored_patch.state, "ready", "{}", stored_patch.reason);
    fs::create_dir(repo.join("zz")).unwrap();
    fs::set_permissions(repo.join("zz"), fs::Permissions::from_mode(0o555)).unwrap();
    let status = git_text(
        &repo,
        &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
    );
    let index = git_text(&repo, &["ls-files", "-s", "-z"]);

    let error = app
        .apply_headless_patch(&project, &attempt.to_string(), &stored_patch.digest)
        .await
        .unwrap_err();
    fs::set_permissions(repo.join("zz"), fs::Permissions::from_mode(0o755)).unwrap();
    assert!(format!("{error:#}").contains("rolled back"), "{error:#}");
    assert!(
        format!("{error:#}").contains("unable to write file 'zz/new.txt'"),
        "{error:#}"
    );
    assert_eq!(
        fs::read_to_string(repo.join("tracked")).unwrap(),
        "committed"
    );
    assert!(!repo.join("made").exists());
    assert!(!repo.join("zz/new.txt").exists());
    assert_eq!(
        git_text(
            &repo,
            &["status", "--porcelain=v1", "-z", "--untracked-files=all"]
        ),
        status
    );
    assert_eq!(git_text(&repo, &["ls-files", "-s", "-z"]), index);
    assert_eq!(head(&repo).await, base);
    assert_eq!(stored(&app, pid, attempt).await.state, "ready");
    app.close().await.unwrap();
}

#[tokio::test]
async fn headless_apply_never_runs_repository_configured_drivers() {
    let TestApp {
        root,
        repo,
        app,
        project,
        ..
    } = test_app().await;
    let pid: i64 = project.parse().unwrap();
    let base = head(&repo).await;
    let attempt = record(&app, pid, &repo, &base, |source| {
        fs::write(source.join("tracked"), "changed").unwrap();
    })
    .await;
    let digest = stored(&app, pid, attempt).await.digest;
    let marker = root.path().join("driver-marker");
    let command = format!("touch {}", marker.display());
    let mut config = fs::OpenOptions::new()
        .append(true)
        .open(repo.join(".git/config"))
        .unwrap();
    use std::io::Write;
    write!(
        config,
        "[core]\n\tfsmonitor = {command}\n[filter \"evil\"]\n\tclean = {command}\n\tsmudge = {command}\n\trequired = false\n"
    )
    .unwrap();
    fs::write(repo.join(".git/info/attributes"), "tracked filter=evil\n").unwrap();

    let error = app
        .apply_headless_patch(&project, &attempt.to_string(), &digest)
        .await
        .unwrap_err();
    assert!(format!("{error:#}").contains("filter driver"), "{error:#}");
    assert!(!marker.exists(), "a repository-configured command ran");
    assert_eq!(
        fs::read_to_string(repo.join("tracked")).unwrap(),
        "committed"
    );
    assert_eq!(stored(&app, pid, attempt).await.state, "ready");
    app.close().await.unwrap();
}

#[tokio::test]
async fn headless_patch_keeps_non_ascii_names_unquoted_and_rejects_control_characters() {
    let TestApp {
        root: _root,
        repo,
        app,
        project,
        ..
    } = test_app().await;
    let pid: i64 = project.parse().unwrap();
    let base = head(&repo).await;
    let attempt = record(&app, pid, &repo, &base, |source| {
        fs::write(source.join("café.txt"), "accented").unwrap();
    })
    .await;
    let stored_patch = stored(&app, pid, attempt).await;
    assert_eq!(stored_patch.state, "ready", "{}", stored_patch.reason);
    assert!(
        stored_patch
            .patch
            .contains("diff --git a/café.txt b/café.txt")
    );
    app.apply_headless_patch(&project, &attempt.to_string(), &stored_patch.digest)
        .await
        .unwrap();
    assert_eq!(
        fs::read_to_string(repo.join("café.txt")).unwrap(),
        "accented"
    );

    let control = record(&app, pid, &repo, &base, |source| {
        fs::write(source.join("bad\tname.txt"), "x").unwrap();
    })
    .await;
    let rejected = stored(&app, pid, control).await;
    assert_eq!(rejected.state, "rejected");
    assert!(
        rejected.reason.contains("Unsupported path name"),
        "{}",
        rejected.reason
    );
    app.close().await.unwrap();
}

#[tokio::test]
async fn headless_export_survives_setup_stderr_noise() {
    let TestApp {
        root: _root,
        app,
        project,
        ..
    } = test_app().await;
    let approval = app
        .prepare_headless_with(&project, AiProvider::Codex, fake(script_edit_tracked()))
        .await
        .unwrap();
    // Setup output must not reach the export pipe: make the bootstrap write to stderr first.
    let root = app
        .headless
        .state
        .lock()
        .unwrap()
        .pending
        .as_ref()
        .unwrap()
        .root
        .path()
        .to_owned();
    let audit = root.join("provider/audit.py");
    let original = fs::read_to_string(&audit).unwrap();
    fs::write(
        &audit,
        format!(
            "import sys\nsys.stderr.write({:?})\n{original}",
            "setup noise\n"
        ),
    )
    .unwrap();
    app.approve_headless(&approval.token, "synthetic prompt".into())
        .await
        .unwrap();
    assert_eq!(state(&app, &project).await, "succeeded");
    let attempt = app.headless_attempts(&project).await.unwrap()[0].id.clone();
    let view = app.headless_patch(&project, &attempt).await.unwrap();
    assert_eq!(view.state, "ready", "{}", view.reason);
    assert!(view.patch.contains("+changed by provider"));
    app.close().await.unwrap();
}

fn script_edit_tracked() -> String {
    format!(
        "import sys\nsys.stdin.read()\nopen('tracked', 'w').write('changed by provider')\nprint({:?}, end='', flush=True)\n",
        success()
    )
}

#[tokio::test]
async fn headless_export_finishes_within_its_own_bound_for_a_large_workspace() {
    let TestApp {
        root: _root,
        repo,
        app,
        project,
        ..
    } = test_app().await;
    // The base carries 8000 unchanged files (the snapshot cap) and the provider adds
    // 11000 more, so the export walks about 20000 entries and compares every unchanged
    // file. It must finish inside its own bound and reject, not fail the run.
    fs::create_dir(repo.join("bulk")).unwrap();
    for index in 0..8000 {
        fs::write(repo.join("bulk").join(format!("{index:05}.txt")), "bulk").unwrap();
    }
    git(&repo, &["add", "bulk"]);
    git(&repo, &["commit", "-q", "-m", "bulk"]);
    let script = format!(
        "import os, sys\nsys.stdin.read()\nfor d in range(11):\n    os.mkdir('many%d' % d)\n    for i in range(1000):\n        open('many%d/f%d' % (d, i), 'w').close()\nprint({:?}, end='', flush=True)\n",
        success()
    );
    let started = std::time::Instant::now();
    let attempt = run_provider(&app, &project, script).await;
    eprintln!("large export run took {:?}", started.elapsed());
    let view = app.headless_patch(&project, &attempt).await.unwrap();
    assert_eq!(view.state, "rejected", "{}", view.reason);
    assert!(
        view.reason.contains("more than 1000 files"),
        "{}",
        view.reason
    );
    app.close().await.unwrap();
}

#[test]
fn successful_export_wait_is_bounded_separately_from_the_stop_timeout() {
    // The provider's namespace, including the export, gets 30 s after a successful
    // exit; reverting to the 2 s stop timeout fails here and in the large-workspace run.
    assert_eq!(sandbox::EXPORT_TIMEOUT, Duration::from_secs(30));
    assert!(sandbox::EXPORT_TIMEOUT > sandbox::STOP_TIMEOUT);
}

#[tokio::test]
async fn headless_export_waits_for_a_slow_successful_exit_beyond_the_stop_timeout() {
    let TestApp {
        root: _root,
        app,
        project,
        ..
    } = test_app().await;
    // The stream reports success, then the namespace takes 2.5 s to exit (longer than
    // STOP_TIMEOUT). The export must still be collected, so the run is not Failed.
    let script = format!(
        "import sys, time\nsys.stdin.read()\nopen('tracked', 'w').write('changed by provider')\nprint({:?}, end='', flush=True)\ntime.sleep(2.5)\n",
        success()
    );
    let attempt = run_provider(&app, &project, script).await;
    let view = app.headless_patch(&project, &attempt).await.unwrap();
    assert_eq!(view.state, "ready", "{}", view.reason);
    app.close().await.unwrap();
}

#[tokio::test]
async fn headless_apply_rollback_runs_no_repository_hooks() {
    let TestApp {
        root,
        repo,
        app,
        project,
        ..
    } = test_app().await;
    let pid: i64 = project.parse().unwrap();
    let base = head(&repo).await;
    let attempt = record(&app, pid, &repo, &base, |source| {
        fs::write(source.join("tracked"), "changed").unwrap();
        fs::create_dir(source.join("zz")).unwrap();
        fs::write(source.join("zz/new.txt"), "blocked").unwrap();
    })
    .await;
    let stored_patch = stored(&app, pid, attempt).await;
    assert_eq!(stored_patch.state, "ready", "{}", stored_patch.reason);
    let marker = root.path().join("post-checkout-ran");
    let hook = repo.join(".git/hooks/post-checkout");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    fs::write(&hook, format!("#!/bin/sh\ntouch '{}'\n", marker.display())).unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    fs::create_dir(repo.join("zz")).unwrap();
    fs::set_permissions(repo.join("zz"), fs::Permissions::from_mode(0o555)).unwrap();

    let error = app
        .apply_headless_patch(&project, &attempt.to_string(), &stored_patch.digest)
        .await
        .unwrap_err();
    fs::set_permissions(repo.join("zz"), fs::Permissions::from_mode(0o755)).unwrap();
    assert!(format!("{error:#}").contains("rolled back"), "{error:#}");
    assert_eq!(
        fs::read_to_string(repo.join("tracked")).unwrap(),
        "committed"
    );
    // TASK-022 review: rollback restores through git, which must not run hooks.
    assert!(!marker.exists(), "rollback ran the post-checkout hook");
    app.close().await.unwrap();
}

/// BL-064: a patch that adds or changes any `.gitattributes` could attach a filter
/// driver to a patched path, so it is refused at derivation and at apply.
#[tokio::test]
async fn headless_patch_refuses_gitattributes_at_any_depth() {
    let TestApp {
        root: _root,
        repo,
        app,
        project,
        ..
    } = test_app().await;
    let pid: i64 = project.parse().unwrap();
    let base = head(&repo).await;

    let nested = record(&app, pid, &repo, &base, |source| {
        fs::create_dir(source.join("docs")).unwrap();
        fs::write(source.join("docs/.gitattributes"), "*.txt filter=evil\n").unwrap();
        fs::write(source.join("tracked"), "changed").unwrap();
    })
    .await;
    let rejected = stored(&app, pid, nested).await;
    assert_eq!(rejected.state, "rejected");
    assert!(
        rejected.reason.contains(".gitattributes"),
        "{}",
        rejected.reason
    );

    let crafted = [
        "diff --git a/.gitattributes b/.gitattributes\nnew file mode 100644\nindex 0000000..1111111\n--- /dev/null\n+++ b/.gitattributes\n@@ -0,0 +1 @@\n+tracked filter=evil\n",
        "diff --git a/docs/.gitattributes b/docs/.gitattributes\nnew file mode 100644\nindex 0000000..1111111\n--- /dev/null\n+++ b/docs/.gitattributes\n@@ -0,0 +1 @@\n+* filter=evil\n",
        "diff --git a/.GitAttributes b/.GitAttributes\nnew file mode 100644\nindex 0000000..1111111\n--- /dev/null\n+++ b/.GitAttributes\n@@ -0,0 +1 @@\n+tracked filter=evil\n",
    ];
    for (index, text) in crafted.iter().enumerate() {
        let attempt = app.store.start_headless(pid, "codex", &base).await.unwrap();
        app.store
            .finish_headless(attempt, "succeeded")
            .await
            .unwrap();
        let digest = patch::sha256_hex(text.as_bytes());
        app.store
            .record_headless_patch(attempt, &base, &digest, text, None)
            .await
            .unwrap();
        let error = app
            .apply_headless_patch(&project, &attempt.to_string(), &digest)
            .await
            .unwrap_err();
        assert!(
            format!("{error:#}").contains(".gitattributes"),
            "case {index}: {error:#}"
        );
        assert!(!repo.join(".gitattributes").exists(), "case {index}");
        assert!(!repo.join("docs/.gitattributes").exists(), "case {index}");
        assert!(!repo.join(".GitAttributes").exists(), "case {index}");
        assert_eq!(stored(&app, pid, attempt).await.state, "ready");
    }
    assert_eq!(
        fs::read_to_string(repo.join("tracked")).unwrap(),
        "committed"
    );
    app.close().await.unwrap();
}

/// BL-065: a failed removal of an added file must not stop the restore of the
/// base paths; both failures are reported together.
#[tokio::test]
async fn headless_restore_attempts_every_step_after_a_failed_removal() {
    let TestApp {
        root: _root,
        repo,
        app,
        ..
    } = test_app().await;
    let base = head(&repo).await;
    fs::write(repo.join("tracked"), "changed").unwrap();
    fs::create_dir(repo.join("ro")).unwrap();
    fs::write(repo.join("ro/new.txt"), "added").unwrap();
    // The removal of ro/new.txt fails; it comes first in the patch order.
    fs::set_permissions(repo.join("ro"), fs::Permissions::from_mode(0o555)).unwrap();
    let paths = vec!["ro/new.txt".to_owned(), "tracked".to_owned()];
    let result = patch::restore_base(&repo, &base, &paths, &[]).await;
    fs::set_permissions(repo.join("ro"), fs::Permissions::from_mode(0o755)).unwrap();

    let error = result.unwrap_err();
    assert!(format!("{error:#}").contains("ro/new.txt"), "{error:#}");
    assert_eq!(
        fs::read_to_string(repo.join("tracked")).unwrap(),
        "committed",
        "the base path was not restored after the failed removal"
    );
    app.close().await.unwrap();
}

/// BL-063: the bootstrap's workspace export stalls for more than 2 s after the
/// provider exits. The successful run must still yield a ready patch.
#[tokio::test]
async fn headless_export_waits_for_a_stalled_bootstrap_export_after_provider_exit() {
    let TestApp {
        root: _root,
        app,
        project,
        ..
    } = test_app().await;
    let approval = app
        .prepare_headless_with(&project, AiProvider::Codex, fake(script_edit_tracked()))
        .await
        .unwrap();
    // The bootstrap runs this trusted audit.py before the export. It delays the
    // first workspace scan, which only the export performs, by 4 s once, so the
    // export finishes more than 2 s after the provider exited.
    let root = app
        .headless
        .state
        .lock()
        .unwrap()
        .pending
        .as_ref()
        .unwrap()
        .root
        .path()
        .to_owned();
    let audit = root.join("provider/audit.py");
    let original = fs::read_to_string(&audit).unwrap();
    fs::write(
        &audit,
        format!(
            "import os as _os, sys as _sys, time as _time\n_original_scandir = _os.scandir\ndef _stalled_scandir(path='.'):\n    if _sys._getframe(1).f_code.co_name == 'scan':\n        _os.scandir = _original_scandir\n        _time.sleep(4)\n    return _original_scandir(path)\n_os.scandir = _stalled_scandir\n{original}"
        ),
    )
    .unwrap();
    app.approve_headless(&approval.token, "synthetic prompt".into())
        .await
        .unwrap();
    assert_eq!(state(&app, &project).await, "succeeded");
    let attempt = app.headless_attempts(&project).await.unwrap()[0].id.clone();
    let view = app.headless_patch(&project, &attempt).await.unwrap();
    assert_eq!(view.state, "ready", "{}", view.reason);
    assert!(view.patch.contains("+changed by provider"));
    app.close().await.unwrap();
}

/// BL-063: a failed restore after a failed apply drives the patch to `interrupted`
/// and keeps the error that explains it.
#[tokio::test]
async fn headless_apply_failed_restore_marks_the_patch_interrupted() {
    let TestApp {
        root: _root,
        repo,
        app,
        project,
        ..
    } = test_app().await;
    let pid: i64 = project.parse().unwrap();
    let base = head(&repo).await;
    let attempt = record(&app, pid, &repo, &base, |source| {
        fs::write(source.join("tracked"), "changed").unwrap();
    })
    .await;
    let digest = stored(&app, pid, attempt).await.digest;

    patch::APPLY_FAULT
        .lock()
        .unwrap()
        .insert(repo.to_str().unwrap().to_owned());
    patch::RESTORE_FAULT
        .lock()
        .unwrap()
        .insert(repo.to_str().unwrap().to_owned());
    let error = app
        .apply_headless_patch(&project, &attempt.to_string(), &digest)
        .await
        .unwrap_err();
    assert!(
        format!("{error:#}").contains("could not be verified as restored"),
        "{error:#}"
    );
    let interrupted = stored(&app, pid, attempt).await;
    assert_eq!(interrupted.state, "interrupted");
    assert!(
        interrupted.reason.contains("Injected restore failure"),
        "{}",
        interrupted.reason
    );
    app.close().await.unwrap();
}
