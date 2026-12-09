-- Reconstruct the active UTC intervals. A zero-duration completion is counted
-- on its start day. A positive interval owns time up to, excluding, its end.
WITH RECURSIVE
    today(day) AS (SELECT date(?1 / 1000.0, 'unixepoch', 'localtime')),
    week(day) AS (SELECT date(day, '-6 days', 'weekday 1') FROM today),
    -- Pad the UTC dates to cover local offsets on either side of the week.
    -- The exact filter is applied to the local date of each slice below.
    week_bounds(first_ms, last_ms) AS (
        SELECT unixepoch(day, '-1 day') * 1000, unixepoch(day, '+8 days') * 1000
        FROM week
    ),
    intervals(id, project_id, start_ms, end_ms) AS (
        SELECT f.id, f.project_id, COALESCE(s.started_utc_ms, f.started_utc_ms),
               COALESCE(s.started_utc_ms + s.elapsed_ms, f.started_utc_ms)
        FROM focus_sessions f LEFT JOIN focus_segments s ON s.session_id = f.id
        WHERE f.status = 'completed'
    ),
    -- Align the bounded intervals to UTC minute boundaries, where local
    -- midnight and DST changes can occur. A local date can recur after a rollback.
    minutes(id, project_id, start_ms, end_ms, next_ms) AS (
        SELECT id, project_id, start_ms, end_ms,
               start_ms + 60000 - ((start_ms % 60000 + 60000) % 60000)
        FROM intervals, week_bounds
        WHERE intervals.end_ms >= first_ms AND intervals.start_ms < last_ms
        UNION ALL
        SELECT id, project_id, next_ms, end_ms, next_ms + 60000
        FROM minutes
        WHERE next_ms < end_ms
    ),
    -- A UTC minute whose local date changes inside it (zones with second-level
    -- offsets) is split at whole seconds. Local offsets are whole seconds, so
    -- every local-date boundary falls on a whole UTC second.
    seconds(id, project_id, start_ms, end_ms, next_ms) AS (
        SELECT id, project_id, start_ms, MIN(end_ms, next_ms),
               start_ms + 1000 - ((start_ms % 1000 + 1000) % 1000)
        FROM minutes
        WHERE date(start_ms / 1000.0, 'unixepoch', 'localtime')
              != date((MIN(end_ms, next_ms) - 1) / 1000.0, 'unixepoch', 'localtime')
        UNION ALL
        SELECT id, project_id, next_ms, end_ms, next_ms + 1000
        FROM seconds
        WHERE next_ms < end_ms
    ),
    slices(id, project_id, day, elapsed_ms) AS (
        SELECT id, project_id, date(start_ms / 1000.0, 'unixepoch', 'localtime'),
               MIN(end_ms, next_ms) - start_ms
        FROM minutes
        WHERE date(start_ms / 1000.0, 'unixepoch', 'localtime')
              = date((MIN(end_ms, next_ms) - 1) / 1000.0, 'unixepoch', 'localtime')
        UNION ALL
        SELECT id, project_id, date(start_ms / 1000.0, 'unixepoch', 'localtime'),
               MIN(end_ms, next_ms) - start_ms
        FROM seconds
    ),
    totals(period, project_id, elapsed_ms, sessions) AS (
        SELECT slices.day, project_id, SUM(elapsed_ms), COUNT(DISTINCT id)
        FROM slices, week
        WHERE slices.day >= week.day AND slices.day < date(week.day, '+7 days')
        GROUP BY slices.day, project_id
        UNION ALL
        SELECT 'week', project_id, SUM(elapsed_ms), COUNT(DISTINCT id)
        FROM slices, week
        WHERE slices.day >= week.day AND slices.day < date(week.day, '+7 days')
        GROUP BY project_id
    )
SELECT period, period = today.day AS today, p.path AS project_path, elapsed_ms, sessions
FROM totals LEFT JOIN projects p ON p.id = totals.project_id CROSS JOIN today
ORDER BY period DESC, project_path;
