# Focus timer and statistics

The Focus page starts a 1–180 minute session with a default of 25 minutes. It can attribute the session to any registered project, including a project whose directory is currently unavailable. Start, pause, resume, finish, and discard work independently of navigation. The timer completes automatically when its target is reached. The Overview shows the current state.

App core owns one timer per data directory. A bounded worker serializes timer actions and checkpoints running time every five seconds. Each active segment has a UTC start and a duration measured with a monotonic clock. Pausing commits the current segment and resuming anchors a new one. After a restart, an active record becomes interrupted and retains the last committed time. Retrying a successful finish with the same session ID leaves the record unchanged.

SQLite assigns each part of a UTC interval to the local calendar date in effect, including clock changes that skip midnight or return to the previous date. Completed statistics cover today and the Monday-started calendar week, with per-day and per-project breakdowns. A session can contribute to more than one day and counts once in the week. Interrupted sessions appear in history with their saved duration. History loads 50 records at a time.
