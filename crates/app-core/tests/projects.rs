use devdeck_core::App;
use std::{fs, os::unix::fs::symlink};

#[tokio::test]
async fn concurrent_registrations_of_canonical_aliases_share_one_durable_id() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("project");
    fs::create_dir(&path).unwrap();
    let alias = root.path().join("alias");
    symlink(&path, &alias).unwrap();
    let spelling = format!("{}/../project/", path.display());
    let data = root.path().join("data");
    let app = App::open(&data).await.unwrap();
    let (first, second) = tokio::join!(
        app.register_project(&spelling),
        app.register_project(alias.to_str().unwrap())
    );
    let project = first.unwrap();
    assert_eq!(project, second.unwrap());
    assert_eq!(project.path, path.canonicalize().unwrap().to_str().unwrap());
    assert!(project.available);
    app.close().await.unwrap();

    let app = App::open(&data).await.unwrap();
    assert_eq!(app.projects().await.unwrap(), [project]);
    app.close().await.unwrap();
}

#[tokio::test]
async fn missing_files_and_replacement_symlinks_are_unavailable_and_refuse_launch() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("project");
    fs::create_dir(&path).unwrap();
    let app = App::open(&root.path().join("data")).await.unwrap();
    let project = app.register_project(path.to_str().unwrap()).await.unwrap();
    fs::remove_dir(&path).unwrap();
    for replacement in [None, Some(false), Some(true)] {
        match replacement {
            Some(false) => fs::write(&path, "file").unwrap(),
            Some(true) => symlink(root.path(), &path).unwrap(),
            None => {}
        }
        assert!(!app.projects().await.unwrap()[0].available);
        let error = app
            .launch_project(&project.id, "/bin/sh".into())
            .await
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("Project directory is unavailable")
        );
        assert!(app.engine().list().is_empty());
        if replacement.is_some() {
            fs::remove_file(&path).unwrap();
        }
    }
    fs::create_dir(&path).unwrap();
    assert!(app.projects().await.unwrap()[0].available);
    app.close().await.unwrap();
}

#[tokio::test]
async fn discovery_lists_only_immediate_directories_and_requires_explicit_registration() {
    let root = tempfile::tempdir().unwrap();
    let canonical = root.path().canonicalize().unwrap();
    let scan = canonical.join("scan");
    let project = scan.join("project");
    fs::create_dir_all(project.join("nested")).unwrap();
    fs::write(scan.join("not-a-directory"), "").unwrap();
    symlink(&canonical, scan.join("outside")).unwrap();
    symlink(&project, scan.join("inside")).unwrap();
    symlink("/proc", scan.join("proc")).unwrap();
    let app = App::open(&canonical.join("data")).await.unwrap();

    let results = app.discover_projects(scan.to_str().unwrap()).await.unwrap();
    assert_eq!(results.paths, [project.to_str().unwrap()]);
    assert!(!results.truncated);
    assert!(app.projects().await.unwrap().is_empty());
    let error = app.discover_projects("/proc").await.unwrap_err();
    assert!(error.to_string().contains("outside"), "{error:#}");
    assert!(app.discover_projects("/sys").await.is_err());
    app.close().await.unwrap();
}

#[tokio::test]
async fn project_ipc_inputs_are_validated_before_directory_or_database_lookup() {
    let root = tempfile::tempdir().unwrap();
    let app = App::open(root.path()).await.unwrap();
    let oversized = format!("/{}", "a".repeat(4095));
    for (path, message) in [
        ("", "absolute directory"),
        ("relative", "absolute directory"),
        ("/contains\0nul", "Invalid project path"),
        (&oversized, "Invalid project path"),
    ] {
        let register = app.register_project(path).await.unwrap_err();
        let discover = app.discover_projects(path).await.unwrap_err();
        assert!(register.to_string().contains(message), "{register:#}");
        assert!(discover.to_string().contains(message), "{discover:#}");
    }
    for id in [
        "",
        "-1",
        "bad",
        "0",
        "01",
        "9223372036854775808",
        "1".repeat(100).as_str(),
    ] {
        let error = app.launch_project(id, "/bin/sh".into()).await.unwrap_err();
        assert!(
            error.to_string().contains("Invalid project ID"),
            "{error:#}"
        );
    }
    let error = app.launch_project("1", "/bin/sh".into()).await.unwrap_err();
    assert!(error.to_string().contains("Unknown project"));
    assert!(app.projects().await.unwrap().is_empty());
    assert!(app.engine().list().is_empty());
    app.close().await.unwrap();
}
