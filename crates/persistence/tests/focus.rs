use devdeck_persistence::{FocusSegment, FocusTotal, Store};
use sqlx::{Connection, SqliteConnection, migrate::Migrate, sqlite::SqliteConnectOptions};
use std::process::Command;

async fn complete(store: &Store, project: Option<i64>, start: i64, end: i64) {
    let id = store.start_focus(project, start * 1000).await.unwrap();
    store
        .save_focus(
            id,
            Some(FocusSegment {
                number: 0,
                started_utc_ms: start * 1000,
                elapsed_ms: (end - start) * 1000,
            }),
            true,
        )
        .await
        .unwrap();
}

fn row<'a>(rows: &'a [FocusTotal], period: &str, project: Option<&str>) -> &'a FocusTotal {
    rows.iter()
        .find(|row| row.period == period && row.project_path.as_deref() == project)
        .unwrap()
}

#[test]
fn focus_local_days_split_midnight_on_both_dst_transitions() {
    for zone in ["America/New_York", "Europe/Berlin"] {
        run_in_zone(zone, "focus_dst_in_child");
    }
}

fn run_in_zone(zone: &str, test: &str) {
    // SQLite uses the process time zone. Set TZ in an isolated test process
    // before SQLite or any other threads are started.
    let result = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test, "--nocapture"])
        .env("TZ", zone)
        .env("DEVDECK_FOCUS_DST_CHILD", "1")
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{zone}: {}{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
}

#[test]
fn focus_splits_cairo_spring_forward_at_skipped_midnight() {
    run_in_zone("Africa/Cairo", "focus_midnight_transition_in_child");
}

#[test]
fn focus_counts_goose_bay_time_after_date_rolls_back() {
    run_in_zone("America/Goose_Bay", "focus_midnight_transition_in_child");
}

#[test]
fn focus_splits_monrovia_second_level_offset_at_exact_midnight() {
    run_in_zone("Africa/Monrovia", "focus_second_offset_in_child");
}

#[tokio::test]
async fn focus_second_offset_in_child() {
    if std::env::var_os("DEVDECK_FOCUS_DST_CHILD").is_none() {
        return;
    }
    // Africa/Monrovia was UTC-00:44:30 until 1972-01-07 00:00 local, which is
    // 00:44:30 UTC. The UTC minute 00:44 to 00:45 therefore holds 30 seconds on
    // 1972-01-06 and 30 seconds on 1972-01-07.
    assert_eq!(std::env::var("TZ").unwrap(), "Africa/Monrovia");
    let (start, end) = (63_593_040, 63_593_100);
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(&root.path().join("focus.sqlite"))
        .await
        .unwrap();
    complete(&store, None, start, end).await;

    let totals = store.focus_statistics(end * 1000).await.unwrap();
    assert_eq!(totals.len(), 3);
    for day in ["1972-01-06", "1972-01-07"] {
        let total = row(&totals, day, None);
        assert_eq!((total.elapsed_ms, total.sessions), (30_000, 1), "{day}");
    }
    let week = row(&totals, "week", None);
    assert_eq!((week.elapsed_ms, week.sessions), (60_000, 1));
}

#[tokio::test]
async fn focus_midnight_transition_in_child() {
    if std::env::var_os("DEVDECK_FOCUS_DST_CHILD").is_none() {
        return;
    }
    let (start, end, days) = match std::env::var("TZ").unwrap().as_str() {
        // 23:30 on April 25 to 01:30 on April 26, with the hour at midnight skipped.
        "Africa/Cairo" => (
            1_714_080_600,
            1_714_084_200,
            [("2024-04-25", 30), ("2024-04-26", 30)],
        ),
        // 23:30 on October 31 to 00:30 on November 1, with a rollback
        // at 00:01 to 23:01 on October 31.
        "America/Goose_Bay" => (
            1_257_042_600,
            1_257_049_800,
            [("2009-10-31", 89), ("2009-11-01", 31)],
        ),
        zone => panic!("unexpected TZ: {zone}"),
    };
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(&root.path().join("focus.sqlite"))
        .await
        .unwrap();
    complete(&store, None, start, end).await;

    let totals = store.focus_statistics(end * 1000).await.unwrap();
    assert_eq!(totals.len(), 3);
    for (day, minutes) in days {
        let total = row(&totals, day, None);
        assert_eq!(
            (total.elapsed_ms, total.sessions),
            (minutes * 60_000, 1),
            "{day}"
        );
    }
    let week = row(&totals, "week", None);
    assert_eq!((week.elapsed_ms, week.sessions), ((end - start) * 1000, 1));
}

#[tokio::test]
async fn focus_dst_in_child() {
    if std::env::var_os("DEVDECK_FOCUS_DST_CHILD").is_none() {
        return;
    }
    // Each UTC interval starts Saturday at 23:30 and ends Sunday at 04:30.
    // On spring-forward Sunday it contains 3.5 actual hours after midnight,
    // while on fall-back Sunday it contains 5.5 (including the repeated hour).
    let cases = match std::env::var("TZ").unwrap().as_str() {
        "America/New_York" => [
            (
                "2024-03-09",
                "2024-03-10",
                1_710_045_000,
                1_710_059_400,
                1_710_131_400,
            ),
            (
                "2024-11-02",
                "2024-11-03",
                1_730_604_600,
                1_730_626_200,
                1_730_698_200,
            ),
        ],
        "Europe/Berlin" => [
            (
                "2024-03-30",
                "2024-03-31",
                1_711_837_800,
                1_711_852_200,
                1_711_924_200,
            ),
            (
                "2024-10-26",
                "2024-10-27",
                1_729_978_200,
                1_729_999_800,
                1_730_071_800,
            ),
        ],
        zone => panic!("unexpected TZ: {zone}"),
    };
    for (index, (saturday, sunday, start, end, monday)) in cases.into_iter().enumerate() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(&root.path().join("focus.sqlite"))
            .await
            .unwrap();
        let project = store.register_project("/work/one").await.unwrap();
        let other = store.register_project("/work/two").await.unwrap();
        complete(&store, Some(project.id), start, end).await;
        complete(&store, None, end - 60, end).await;
        complete(&store, Some(other.id), end - 600, end).await;
        complete(&store, Some(project.id), end - 300, end).await;

        let totals = store.focus_statistics(end * 1000).await.unwrap();
        let previous = row(&totals, saturday, Some("/work/one"));
        assert_eq!(
            (previous.elapsed_ms, previous.sessions, previous.today),
            (1_800_000, 1, false)
        );
        let transition = row(&totals, sunday, Some("/work/one"));
        let transition_ms = [12_600_000, 19_800_000][index];
        assert_eq!(
            (transition.elapsed_ms, transition.sessions, transition.today),
            (transition_ms + 300_000, 2, true)
        );
        assert_eq!(row(&totals, sunday, Some("/work/two")).elapsed_ms, 600_000);
        assert_eq!(row(&totals, sunday, None).elapsed_ms, 60_000);
        let week = row(&totals, "week", Some("/work/one"));
        assert_eq!(
            (week.elapsed_ms, week.sessions),
            (transition_ms + 2_100_000, 2)
        );

        // A session crossing from Sunday into Monday contributes only its
        // Monday portion to the new week's statistics.
        complete(&store, Some(project.id), monday - 3600, monday).await;
        let next_week = store.focus_statistics(monday * 1000).await.unwrap();
        assert_eq!(next_week.len(), 2);
        assert!(
            next_week
                .iter()
                .all(|row| row.elapsed_ms == 1_800_000 && row.sessions == 1)
        );
    }
}

#[tokio::test]
async fn focus_migrates_from_v4_with_existing_projects_and_run_profiles() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("focus.sqlite");
    let mut db = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(&path)
            .create_if_missing(true),
    )
    .await
    .unwrap();
    db.ensure_migrations_table().await.unwrap();
    for migration in sqlx::migrate!()
        .iter()
        .filter(|migration| migration.version <= 4)
    {
        db.apply(migration).await.unwrap();
    }
    sqlx::query("INSERT INTO projects VALUES (42, '/work/migrated')")
        .execute(&mut db)
        .await
        .unwrap();
    sqlx::query("INSERT INTO run_profiles VALUES (42, 'Compile', '/bin/true', '[]', '')")
        .execute(&mut db)
        .await
        .unwrap();
    db.close().await.unwrap();

    let store = Store::open(&path).await.unwrap();
    assert!(store.run_profile(42, "Compile").await.unwrap().is_some());
    let start = 1_710_045_000;
    complete(&store, Some(42), start, start + 60).await;
    let history = store.focus_history(None).await.unwrap();
    assert_eq!(history[0].project_path.as_deref(), Some("/work/migrated"));
    assert_eq!(history[0].started_utc_ms, start * 1000);
    assert_eq!(history[0].elapsed_ms, 60_000);
    assert!(
        store
            .focus_history(Some(history[0].id))
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn completion_failure_rolls_back_time_and_can_be_retried() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("focus.sqlite");
    let store = Store::open(&path).await.unwrap();
    let mut db = SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&path))
        .await
        .unwrap();
    sqlx::query(
        "CREATE TRIGGER reject_completion BEFORE UPDATE OF status ON focus_sessions
         WHEN NEW.status = 'completed' BEGIN SELECT RAISE(ABORT, 'test rejection'); END",
    )
    .execute(&mut db)
    .await
    .unwrap();
    let utc = 1_710_045_000_000;
    let id = store.start_focus(None, utc).await.unwrap();
    let mut segment = FocusSegment {
        number: 0,
        started_utc_ms: utc,
        elapsed_ms: 5_000,
    };
    store.save_focus(id, Some(segment), false).await.unwrap();
    segment.elapsed_ms = 10_000;
    assert!(store.save_focus(id, Some(segment), true).await.is_err());
    let saved_ms: i64 = sqlx::query_scalar("SELECT elapsed_ms FROM focus_segments")
        .fetch_one(&mut db)
        .await
        .unwrap();
    assert_eq!(saved_ms, 5_000);
    assert!(store.focus_history(None).await.unwrap().is_empty());

    sqlx::query("DROP TRIGGER reject_completion")
        .execute(&mut db)
        .await
        .unwrap();
    store.save_focus(id, Some(segment), true).await.unwrap();
    segment.elapsed_ms = 15_000;
    store.save_focus(id, Some(segment), true).await.unwrap();
    let history = store.focus_history(None).await.unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].status, "completed");
    assert_eq!(history[0].elapsed_ms, 10_000);
}
