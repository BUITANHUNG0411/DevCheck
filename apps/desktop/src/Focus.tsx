import { useEffect, useRef, useState } from 'react';
import { desktop, errorMessage, focusApi, projectApi, type FocusAction, type FocusRecord,
  type FocusStatus, type FocusTotal, type Project } from './terminal-api';

const HISTORY_PAGE_SIZE = 50;
const durationText = (ms: number) => (ms / 60_000).toLocaleString(undefined, { maximumFractionDigits: 2 }) + ' min';
const projectLabel = (path: string | null) => path ?? 'No project';

export function useFocus(enabled: boolean) {
  const [status, setStatus] = useState<FocusStatus | null>(null);
  const [statusError, setStatusError] = useState('');
  const [actionError, setActionError] = useState('');
  const [busy, setBusy] = useState(false);
  const generation = useRef(0);
  const updating = useRef(false);

  useEffect(() => {
    if (!enabled || !desktop) return;
    let cancelled = false;
    let timeout: ReturnType<typeof setTimeout>;
    async function poll() {
      const request = generation.current;
      if (!updating.current) {
        try {
          const value = await focusApi.status();
          if (!cancelled && request === generation.current) {
            setStatus(value);
            setStatusError('');
          }
        } catch (error) {
          if (!cancelled && request === generation.current) setStatusError(errorMessage(error));
        }
      }
      if (!cancelled) timeout = setTimeout(() => void poll(), 1000);
    }
    void poll();
    return () => { cancelled = true; clearTimeout(timeout); };
  }, [enabled]);

  async function update(action: () => Promise<FocusStatus>) {
    if (updating.current) return;
    updating.current = true;
    generation.current++;
    setBusy(true);
    setActionError('');
    try {
      setStatus(await action());
      setStatusError('');
    } catch (error) {
      setActionError(errorMessage(error));
    } finally {
      updating.current = false;
      setBusy(false);
    }
  }

  return { status, statusError, actionError, busy, update };
}

function countdown(ms: number) {
  const seconds = Math.ceil(ms / 1000);
  return Math.floor(seconds / 60) + ':' + String(seconds % 60).padStart(2, '0');
}

export function FocusSummary({ status, statusError }: ReturnType<typeof useFocus>) {
  if (!desktop) return <p className="state-label unavailable">Unavailable</p>;
  if (statusError) return <p className="state-label failed">{statusError}</p>;
  if (!status) return <p className="state-label loading">Loading focus timer…</p>;
  const { timer } = status;
  return timer
    ? <p>{timer.paused ? 'Paused' : 'Running'} · {countdown(timer.remainingMs)} remaining</p>
    : <p className="muted">No active focus session</p>;
}

function Totals({ label, rows }: { label: string; rows: FocusTotal[] }) {
  const elapsed = rows.reduce((sum, row) => sum + row.elapsedMs, 0);
  const sessions = rows.reduce((sum, row) => sum + row.sessions, 0);
  return <div>
    <h3>{label}</h3>
    <p>{durationText(elapsed)} · {sessions} {sessions === 1 ? 'session' : 'sessions'}</p>
  </div>;
}

export function Focus({ focus }: { focus: ReturnType<typeof useFocus> }) {
  const { status, statusError, actionError, busy, update } = focus;
  const timer = status?.timer;
  const timerId = timer?.id;
  const localDay = new Date().toDateString();
  const [minutes, setMinutes] = useState('25');
  const [project, setProject] = useState('');
  const [projects, setProjects] = useState<Project[]>([]);
  const [projectError, setProjectError] = useState('');
  const [history, setHistory] = useState<FocusRecord[] | null>(null);
  const [totals, setTotals] = useState<FocusTotal[] | null>(null);
  const [historyError, setHistoryError] = useState('');
  const [loadingMore, setLoadingMore] = useState(false);
  const [hasMore, setHasMore] = useState(false);
  const [retry, setRetry] = useState(0);
  const [refreshing, setRefreshing] = useState(false);
  const pageGeneration = useRef(0);

  useEffect(() => {
    if (!desktop) return;
    let cancelled = false;
    void projectApi.list().then(
      list => { if (!cancelled) setProjects(list); },
      error => { if (!cancelled) setProjectError(errorMessage(error)); },
    );
    return () => { cancelled = true; };
  }, []);

  useEffect(() => {
    if (!desktop) return;
    const request = ++pageGeneration.current;
    setLoadingMore(false);
    setHistoryError('');
    // The first page replaces the cursor that Load more would use, so block Load more until it lands.
    setRefreshing(true);
    void Promise.all([focusApi.history(null), focusApi.statistics()]).then(
      ([records, statistics]) => {
        if (request !== pageGeneration.current) return;
        setHistory(records);
        setTotals(statistics);
        setHasMore(records.length === HISTORY_PAGE_SIZE);
        setRefreshing(false);
      },
      error => {
        if (request !== pageGeneration.current) return;
        setHistoryError(errorMessage(error));
        setRefreshing(false);
      },
    );
    return () => { pageGeneration.current++; };
  }, [timerId, localDay, retry]);

  async function loadMore() {
    const before = history?.at(-1)?.id;
    if (!before || loadingMore || refreshing) return;
    const request = pageGeneration.current;
    setLoadingMore(true);
    setHistoryError('');
    try {
      const records = await focusApi.history(before);
      if (request !== pageGeneration.current) return;
      setHistory(current => [...(current ?? []), ...records]);
      setHasMore(records.length === HISTORY_PAGE_SIZE);
    } catch (error) {
      if (request === pageGeneration.current) setHistoryError(errorMessage(error));
    } finally {
      if (request === pageGeneration.current) setLoadingMore(false);
    }
  }

  if (!desktop) return <div className="panel"><p className="state-label unavailable">The focus timer is unavailable.</p></div>;

  function change(action: FocusAction) {
    if (timer) void update(() => focusApi.change(timer.id, action));
  }

  return <div className="focus-view">
    <section className="panel project-panel" aria-labelledby="timer-heading">
      <h2 id="timer-heading">Focus timer</h2>
      {statusError && <p role="alert">{statusError}</p>}
      {actionError && <p role="alert">{actionError}</p>}
      {status?.checkpointError && <p role="alert">Focus time could not be saved. DevDeck will retry.</p>}
      {!status && !statusError && <p role="status">Loading focus timer…</p>}
      {timer && <>
        <p role="timer" aria-label="Time remaining">{countdown(timer.remainingMs)}</p>
        <p>{timer.paused ? 'Paused' : 'Running'} · {projectLabel(timer.projectPath)}</p>
        <div className="pane-actions">
          <button type="button" disabled={busy} onClick={() => change(timer.paused ? 'resume' : 'pause')}>
            {timer.paused ? 'Resume' : 'Pause'}
          </button>
          <button type="button" disabled={busy} onClick={() => change('finish')}>Finish</button>
          <button type="button" disabled={busy} onClick={() => change('discard')}>Discard</button>
        </div>
      </>}
      {status && !timer && <form onSubmit={event => {
        event.preventDefault();
        void update(() => focusApi.start(Number(minutes), project || null));
      }}>
        <label>Duration in minutes<input type="number" min="1" max="180" step="1" required value={minutes}
          onChange={event => setMinutes(event.currentTarget.value)} /></label>
        <label>Project<select value={project} onChange={event => setProject(event.currentTarget.value)}>
          <option value="">No project</option>
          {projects.map(item => <option key={item.id} value={item.id}>{item.path}</option>)}
        </select></label>
        {projectError && <p role="alert">{projectError}</p>}
        <button type="submit" className="primary" disabled={busy}>Start focus</button>
      </form>}
    </section>
    <section className="panel project-panel" aria-labelledby="focus-statistics">
      <h2 id="focus-statistics">Completed focus statistics</h2>
      {totals && <>
        <div className="dashboard">
          <Totals label="Today" rows={totals.filter(row => row.today)} />
          <Totals label="This week" rows={totals.filter(row => row.period === 'week')} />
        </div>
        {totals.length > 0 && <ul>
          {totals.map(row => <li key={JSON.stringify([row.period, row.projectPath])}>
            {row.period === 'week' ? 'This week' : row.period} · {projectLabel(row.projectPath)} · {durationText(row.elapsedMs)} · {row.sessions} {row.sessions === 1 ? 'session' : 'sessions'}
          </li>)}
        </ul>}
      </>}
    </section>
    <section className="panel project-panel" aria-labelledby="focus-history">
      <h2 id="focus-history">Focus history</h2>
      {historyError && <p role="alert">{historyError} <button onClick={() => setRetry(value => value + 1)}>Reload statistics and history</button></p>}
      {!historyError && !history && <p role="status">Loading focus statistics and history…</p>}
      {history?.length === 0 && <p className="muted">No focus sessions yet.</p>}
      {history && history.length > 0 && <ul>
        {history.map(record => <li key={record.id}>
          {new Date(record.startedUtcMs).toLocaleString()} · {projectLabel(record.projectPath)} · {durationText(record.elapsedMs)} · {record.status === 'completed' ? 'Completed' : 'Interrupted'}
        </li>)}
      </ul>}
      {hasMore && <button type="button" disabled={loadingMore || refreshing} onClick={() => void loadMore()}>Load more focus history</button>}
    </section>
  </div>;
}
