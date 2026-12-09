//! TASK-025 A5: a populated database holds no raw terminal output, typed input or
//! environment values. Prompts, transcripts and credentials of headless runs are covered
//! by `headless::tests` (the SQLite scan after a fake provider run).

use devdeck_core::App;
use devdeck_terminal::Launch;
use std::{fs, path::Path};

fn sqlite_files(root: &Path) -> Vec<(String, Vec<u8>)> {
    let mut files = Vec::new();
    for entry in fs::read_dir(root).unwrap().map(Result::unwrap) {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with("devdeck.sqlite")
            && let Ok(bytes) = fs::read(entry.path())
        {
            files.push((name, bytes));
        }
    }
    files
}

fn contains(haystack: &[u8], needle: &str) -> bool {
    haystack
        .windows(needle.len())
        .any(|part| part == needle.as_bytes())
}

#[tokio::test]
async fn sqlite_holds_no_terminal_output_input_or_environment_values() {
    let root = tempfile::tempdir().unwrap();
    let app = App::open(root.path()).await.unwrap();
    let marker = uuid::Uuid::new_v4().simple().to_string();
    // Only the shell's expansion produces `output-<marker>-42`; the typed line holds `$((40+2))`.
    let output = format!("output-{marker}-42");
    let typed = format!("typed-{marker}");
    let environment = format!("environment-{marker}");
    let session = app
        .launch(
            "data-handling",
            Launch::shell(root.path().to_owned(), "/bin/sh".into()),
        )
        .await
        .unwrap();
    let line = format!(
        "DEVDECK_T025_VALUE={environment}; export DEVDECK_T025_VALUE; \
         echo {typed} >/dev/null; echo output-{marker}-$((40+2)); \
         printf '%s\\n' \"$DEVDECK_T025_VALUE\"; exit 0\n"
    );
    app.engine()
        .input(&session.id, line.into_bytes())
        .await
        .unwrap();
    let mut offset = 0;
    let mut seen = Vec::new();
    loop {
        let chunk = app.engine().read(&session.id, offset).await.unwrap();
        offset = chunk.offset + chunk.bytes.len() as u64;
        seen.extend(chunk.bytes);
        if chunk.finished {
            break;
        }
    }
    // The values really passed through the terminal, so their absence below is meaningful.
    assert!(contains(&seen, &output), "shell output marker not produced");
    assert!(
        contains(&seen, &environment),
        "environment value not echoed"
    );
    app.shutdown().await.unwrap();
    app.close().await.unwrap();

    let files = sqlite_files(root.path());
    assert!(
        files.iter().any(|(name, _)| name == "devdeck.sqlite"),
        "database file missing: {:?}",
        files.iter().map(|(name, _)| name).collect::<Vec<_>>()
    );
    for (name, bytes) in &files {
        for value in [&output, &typed, &environment, &marker] {
            assert!(!contains(bytes, value), "{name} contains {value}");
        }
    }
}
