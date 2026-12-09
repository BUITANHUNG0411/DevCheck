import { ArrowRight, ChevronRight, CircleDot, Folder, Pencil, Plus, RotateCcw, Square, TerminalSquare, X } from 'lucide-react';
import { createRoot } from 'react-dom/client';
import { useCallback, useEffect, useLayoutEffect, useRef, useState, type FormEvent } from 'react';
import { desktop, errorMessage, finished, terminalApi, type Session } from './terminal-api';
import { Focus, FocusSummary, useFocus } from './Focus';
import { Projects } from './Projects';
import { TerminalView } from './TerminalView';
import { PANES, selectSession, type Pane, type PaneIds } from './terminal-selection';
import { Appearance, Dashboard, destinations, NowPlayingBody, UnavailableView, useNowPlaying, useTheme, type Destination } from './shell';
import './styles.css';

type Dialog = { kind: 'create'; pane: Pane } | { kind: 'rename' | 'stop'; session: Session };

const HISTORY_PAGE_SIZE = 50;
// Bounds reloads for a completed session that the list reports but History never returns.
const MISSING_HISTORY_RETRIES = 5;
type ListStatus = { kind: 'loading' | 'ready' | 'unavailable' } | { kind: 'error'; message: string };

function stopLabel(session: Session) {
  if (session.scopeCleanupPending) return 'Retry cleanup';
  return session.launch.kind === 'run' ? 'Cancel run' : 'Close terminal';
}

function App() {
  const [page, setPage] = useState<Destination>('Overview');
  const headingRef = useRef<HTMLHeadingElement>(null);
  const focusHeading = useRef(false);
  const theme = useTheme();
  const media = useNowPlaying();
  const focus = useFocus(page === 'Focus' || page === 'Overview');
  const terminalPage = page === 'Overview' || page === 'Terminal';
  const [listStatus, setListStatus] = useState<ListStatus>({ kind: desktop ? 'loading' : 'unavailable' });
  const [sessions, setSessions] = useState<Session[]>([]);
  const [paneIds, setPaneIds] = useState<PaneIds>([null, null]);
  const [openPanes, setOpenPanes] = useState<Pane[]>([0]);
  const [focusedPane, setFocusedPane] = useState<Pane>(0);
  const [splitPosition, setSplitPosition] = useState(50);
  const paneButtons = useRef<(HTMLButtonElement | null)[]>([]);
  const restorePaneFocus = useRef(false);
  const [historyOpen, setHistoryOpen] = useState(false);
  const [history, setHistory] = useState<Session[]>([]);
  const [moreHistory, setMoreHistory] = useState(false);
  const [historyLoading, setHistoryLoading] = useState(false);
  const [historyError, setHistoryError] = useState('');
  const lastHistoryRefresh = useRef<Session[] | null>(null);
  const missingHistoryRetries = useRef(new Map<string, number>());
  // Cursor of the last failed History request, so Retry repeats that exact request.
  const failedHistoryAfter = useRef<Session | null>(null);
  const [error, setError] = useState('');
  const [dialog, setDialog] = useState<Dialog | null>(null);
  const [busy, setBusy] = useState(false);
  const dialogRef = useRef<HTMLDialogElement>(null);
  const [dialogError, setDialogError] = useState('');
  const activeId = paneIds[focusedPane];
  const liveSessions = sessions.filter(session => !finished(session.state));
  // History supplies the page order and cursor. Prefer current metadata for
  // the same session wherever it appears in the workspace.
  const sessionById = new Map([...history, ...sessions].map(session => [session.id, session]));
  const completed = history.map(session => sessionById.get(session.id)!);

  const nextListRequest = useRef(0);
  const lastAppliedRequest = useRef(0);
  const refresh = useCallback(async (isCurrent: () => boolean = () => true) => {
    const request = ++nextListRequest.current;
    try {
      const list = await terminalApi.list();
      if (!isCurrent() || request < lastAppliedRequest.current) return;
      lastAppliedRequest.current = request;
      setSessions(list);
      setListStatus({ kind: 'ready' });
    } catch (error) {
      if (!isCurrent() || request < lastAppliedRequest.current) return;
      lastAppliedRequest.current = request;
      setListStatus({ kind: 'error', message: errorMessage(error) });
    }
  }, []);

  useEffect(() => {
    if (!desktop) return;
    let cancelled = false;
    let timer: ReturnType<typeof setTimeout>;
    async function poll() {
      await refresh(() => !cancelled);
      if (!cancelled) timer = setTimeout(() => void poll(), 700);
    }
    void poll();
    return () => { cancelled = true; clearTimeout(timer); };
  }, [refresh]);

  useLayoutEffect(() => {
    if (focusHeading.current) headingRef.current?.focus();
    focusHeading.current = false;
  }, [page]);

  useLayoutEffect(() => {
    if (restorePaneFocus.current) {
      restorePaneFocus.current = false;
      paneButtons.current[focusedPane]?.focus();
    }
  }, [focusedPane, openPanes, paneIds]);

  useEffect(() => {
    const modal = dialogRef.current;
    if (!dialog || !modal || modal.open) return;
    modal.showModal();
    modal.querySelector<HTMLElement>('input, .dialog-actions button')?.focus();
  }, [dialog]);

  function navigate(next: Destination) {
    if (page === next) {
      headingRef.current?.focus();
      return;
    }
    focusHeading.current = true;
    setPage(next);
  }

  function assignSession(pane: Pane, id: string | null) {
    setPaneIds(current => pane === 0 ? [id, current[1]] : [current[0], id]);
  }

  function select(session: Session) {
    const next = selectSession(paneIds, focusedPane, session.id);
    setPaneIds(next.paneIds);
    setFocusedPane(next.focusedPane);
    setError('');
  }

  function showLaunched(pane: Pane, session: Session, replaces?: string, launchStarted = nextListRequest.current) {
    // A list snapshot requested after the launch began is at least as new as
    // the launch reply, so keep its row rather than regress to the reply state.
    const snapshotNewer = lastAppliedRequest.current > launchStarted;
    // Any list request started before the launch reply can contain an older
    // snapshot. Fence those requests before showing the returned session.
    lastAppliedRequest.current = ++nextListRequest.current;
    setSessions(current => {
      if (snapshotNewer && current.some(value => value.id === session.id)) return current;
      return [session, ...current.filter(value => value.id !== session.id)];
    });
    setPaneIds(current => {
      if (replaces !== undefined && current[pane] !== replaces) return current;
      return pane === 0 ? [session.id, current[1]] : [current[0], session.id];
    });
  }

  function split() {
    const other = focusedPane === 0 ? 1 : 0;
    setOpenPanes([0, 1]);
    setFocusedPane(other);
    restorePaneFocus.current = true;
  }

  function closePane(pane: Pane) {
    assignSession(pane, null);
    if (openPanes.length === 2) {
      const other = pane === 0 ? 1 : 0;
      setOpenPanes([other]);
      setFocusedPane(other);
    }
    restorePaneFocus.current = true;
  }

  const loadHistory = useCallback(async (after: Session | null, pages = 1) => {
    if (historyLoading) return;
    setHistoryLoading(true);
    setHistoryError('');
    try {
      let page = await terminalApi.historyPage(after);
      const items = [...page];
      for (let loaded = 1; loaded < pages && page.length === HISTORY_PAGE_SIZE; loaded++) {
        page = await terminalApi.historyPage(page.at(-1)!);
        items.push(...page);
      }
      failedHistoryAfter.current = null;
      setHistory(current => after ? [...current, ...items] : items);
      setMoreHistory(page.length === HISTORY_PAGE_SIZE);
    } catch (error) {
      failedHistoryAfter.current = after;
      // A failed first page must not leave stale rows that the retry would use as a cursor.
      if (!after) setHistory([]);
      setHistoryError(errorMessage(error));
    } finally {
      setHistoryLoading(false);
    }
  }, [historyLoading]);

  useEffect(() => {
    if (!historyOpen || historyLoading || lastHistoryRefresh.current === sessions) return;
    const loadedIds = new Set(history.map(session => session.id));
    const cursor = moreHistory ? history.at(-1) : undefined;
    const missing = sessions.filter(session =>
      finished(session.state) && !loadedIds.has(session.id) &&
      (missingHistoryRetries.current.get(session.id) ?? 0) < MISSING_HISTORY_RETRIES &&
      (!cursor || session.createdAt > cursor.createdAt ||
        (session.createdAt === cursor.createdAt && session.id > cursor.id)));
    if (missing.length) {
      // The list can observe an exit before it commits to History. Retry at
      // most once per list snapshot, bounded per session, and keep the already
      // loaded pages visible.
      for (const session of missing) {
        missingHistoryRetries.current.set(session.id, (missingHistoryRetries.current.get(session.id) ?? 0) + 1);
      }
      lastHistoryRefresh.current = sessions;
      void loadHistory(null, Math.max(1, Math.ceil(history.length / HISTORY_PAGE_SIZE)));
    }
  }, [historyOpen, historyLoading, sessions, history, moreHistory, loadHistory]);

  async function perform(action: () => Promise<void>, inDialog = false) {
    setBusy(true);
    if (inDialog) setDialogError('');
    else setError('');
    try {
      await action();
      if (inDialog) dialogRef.current?.close();
      await refresh();
    } catch (error) {
      if (inDialog) setDialogError(errorMessage(error));
      else setError(errorMessage(error));
    } finally {
      setBusy(false);
    }
  }

  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!dialog || busy) return;
    const data = new FormData(event.currentTarget);
    void perform(async () => {
      if (dialog.kind === 'create') {
        const launchStarted = nextListRequest.current;
        const session = await terminalApi.create(String(data.get('name')), String(data.get('cwd') ?? '').trim() || null);
        showLaunched(dialog.pane, session, undefined, launchStarted);
      } else if (dialog.kind === 'rename') {
        await terminalApi.rename(dialog.session.id, String(data.get('name')));
      } else {
        await terminalApi.stop(dialog.session.id);
      }
    }, true);
  }

  function startDialog(next: Dialog) {
    setDialogError('');
    setDialog(next);
  }

  function createTerminal() {
    startDialog({ kind: 'create', pane: focusedPane });
  }

  function sessionRows(items: Session[]) {
    return items.map(session => <button key={session.id} className="session-row" aria-pressed={session.id === activeId} onClick={() => select(session)}>
      <TerminalSquare size={16} aria-hidden="true" />
      <span>{session.name}</span>
      <i className={`state-dot ${session.state}`} aria-hidden="true" /><span className="sr-only">{session.state}</span>
    </button>);
  }

  const dialogTitle = dialog?.kind === 'create' ? 'New terminal' : dialog?.kind === 'rename' ? 'Rename terminal' : dialog ? stopLabel(dialog.session) : '';
  const workspace = page === 'Terminal';
  const showSplit = workspace && openPanes.length === 2;

  const terminalStatus = <div role="status">
    {listStatus.kind === 'loading' && <p className="state-label loading">Loading terminal sessions…</p>}
    {listStatus.kind === 'unavailable' && <>
      <p className="state-label unavailable">Unavailable</p>
      <p className="muted">Open DevDeck on the desktop to use local terminals.</p>
    </>}
    {listStatus.kind === 'error' && <>
      <p className="state-label failed">Error</p>
      <p className="muted">{listStatus.message}</p>
    </>}
    {listStatus.kind === 'ready' && (liveSessions.length
      ? <p>{liveSessions.length} active {liveSessions.length === 1 ? 'terminal' : 'terminals'}</p>
      : <p className="state-label empty">No active terminals</p>)}
  </div>;

  return <div className="app">
    <a className="skip-link" href="#page-heading" onClick={event => {
      event.preventDefault();
      headingRef.current?.focus();
    }}>Skip to content</a>
    <aside className="rail" aria-label="Workspace">
      <div className="brand"><div className="brand-mark"><TerminalSquare size={23} /></div><strong>DevDeck</strong></div>
      <nav className="navigation" aria-label="Workspace">
        {(Object.keys(destinations) as Destination[]).map(destination => {
          const Icon = destinations[destination];
          return <button key={destination} aria-current={page === destination ? 'page' : undefined}
            onClick={() => navigate(destination)}>
            <Icon size={17} aria-hidden="true" /> {destination}
          </button>;
        })}
      </nav>
      {terminalPage && <div className="session-navigation">
        <div className="section-title">Terminals <button className="icon-button" aria-label="Create terminal" disabled={!desktop || busy} onClick={createTerminal}><Plus size={16} /></button></div>
        {listStatus.kind === 'ready' && !sessions.length && <p className="muted">No terminal sessions</p>}
        {liveSessions.length > 0 && <section className="session-list" aria-label="Active sessions">
          <h3>Active sessions</h3>
          {sessionRows(liveSessions)}
        </section>}
        {desktop && <button aria-expanded={historyOpen} aria-controls="terminal-history" onClick={() => {
          if (!historyOpen) {
            missingHistoryRetries.current.clear();
            void loadHistory(null);
          }
          setHistoryOpen(!historyOpen);
        }}>Terminal history</button>}
        <section id="terminal-history" className="session-list" aria-label="History" hidden={!historyOpen}>
          <h3>History</h3>
          {sessionRows(completed)}
          {historyLoading && <p role="status">Loading history…</p>}
          {historyError && <p role="alert">{historyError}</p>}
          {!historyLoading && !historyError && !completed.length && <p className="muted">No completed sessions</p>}
          {(moreHistory || historyError) && <button disabled={historyLoading}
            onClick={() => void loadHistory(historyError ? failedHistoryAfter.current : history.at(-1) ?? null)}>
            {historyError ? 'Retry history' : 'Load more history'}
          </button>}
        </section>
      </div>}
      <div className="rail-footer"><CircleDot size={15} /> {desktop ? 'Local workspace' : 'Browser preview'}</div>
    </aside>
    <main>
      <header className="topbar"><span>Workspace</span><ChevronRight size={14} /><strong>{page}</strong></header>
      <div className="content">
        <section className="page-heading">
          <h1 id="page-heading" ref={headingRef} tabIndex={-1}>{page}</h1>
          {terminalPage && <button className="primary" disabled={!desktop || busy} onClick={createTerminal}><Plus size={18} /> New terminal</button>}
        </section>
        {page === 'Overview' && <Dashboard terminals={terminalStatus} focus={<FocusSummary {...focus} />} nowPlaying={<NowPlayingBody {...media} />} />}
        {workspace && <div className="panel workspace-controls">
          {terminalStatus}
          {showSplit
            ? <label>Terminal split position<input type="range" min="25" max="75" value={splitPosition}
                onChange={event => setSplitPosition(event.currentTarget.valueAsNumber)} /></label>
            : <button disabled={!desktop} onClick={split}>Split terminal</button>}
        </div>}
        {page === 'Settings' && <Appearance {...theme} />}
        {page === 'Projects' && <Projects launchStarted={() => nextListRequest.current}
          onLaunch={(session, launchStarted) => {
            setError('');
            showLaunched(focusedPane, session, undefined, launchStarted);
            navigate('Terminal');
          }} />}
        {page === 'Focus' && <Focus focus={focus} />}
        {page === 'Agents' && <UnavailableView page={page} />}
        <div hidden={!terminalPage}>
          {error && !dialog && <div className="error" role="alert"><span>{error}</span><button className="icon-button" aria-label="Dismiss error" onClick={() => setError('')}><X size={16} /></button></div>}
          <section aria-label="Integrated terminal" className="terminal-panes"
            style={showSplit ? { gridTemplateColumns: `minmax(0, ${splitPosition}fr) minmax(0, ${100 - splitPosition}fr)` } : undefined}>
            {PANES.map(pane => {
              if (!openPanes.includes(pane)) return null;
              const id = paneIds[pane];
              const active = id ? sessionById.get(id) : undefined;
              if (!workspace && !active && listStatus.kind !== 'ready' && listStatus.kind !== 'error') return null;
              const launchFromProjects = active?.launch.kind === 'run' || active?.launch.kind === 'interactiveAi';
              const retryCleanup = launchFromProjects && active?.scopeCleanupPending;
              return <section key={pane} aria-label={workspace ? `Terminal pane ${pane + 1}` : undefined}
                className="workbench" hidden={!workspace && focusedPane !== pane}
                onFocusCapture={() => { if (workspace) setFocusedPane(pane); }}>
                  <header className="workbench-header">
                    <div><TerminalSquare size={18} aria-hidden="true" /><h2>{workspace ? `Pane ${pane + 1}` : 'Terminal'}</h2>{active && <span className="selected-name">{active.name}</span>}</div>
                    <div className="pane-actions">
                      {workspace && <>
                        <button className="icon-button" ref={button => { paneButtons.current[pane] = button; }} type="button"
                          aria-label={`Select pane ${pane + 1}`} aria-pressed={focusedPane === pane}
                          onClick={() => setFocusedPane(pane)}><CircleDot size={16} aria-hidden="true" /></button>
                        {(active || showSplit) && <button className="icon-button" aria-label="Close pane"
                          onClick={() => closePane(pane)}><X size={16} /></button>}
                      </>}
                      {active && <>
                        <button className="icon-button" aria-label="Rename terminal" disabled={busy}
                          onClick={() => startDialog({ kind: 'rename', session: active })}><Pencil size={15} /></button>
                        {finished(active.state) && !retryCleanup
                          ? !launchFromProjects && <button className="icon-button" aria-label="Restart terminal" disabled={busy}
                              onClick={() => {
                                setFocusedPane(pane);
                                void perform(async () => {
                                  const launchStarted = nextListRequest.current;
                                  showLaunched(pane, await terminalApi.restart(active.id), active.id, launchStarted);
                                });
                              }}><RotateCcw size={15} /></button>
                          : <button className="icon-button" aria-label={stopLabel(active)} disabled={busy}
                              onClick={() => startDialog({ kind: 'stop', session: active })}><Square size={15} /></button>}
                      </>}
                    </div>
                  </header>
                  {active ? <>
                    <TerminalView key={active.id} session={active} onError={setError}
                      focusOtherPane={showSplit ? () => paneButtons.current[pane === 0 ? 1 : 0]?.focus() : undefined} />
                    {active.error && <p className="session-error" role="status">{active.error}</p>}
                    <footer className="terminal-status">
                      <span className="status"><i className={`state-dot ${active.state}`} />{active.state}</span>
                      {active.pid !== null && <span>PID {active.pid}</span>}
                      {active.processGroup !== null && <span>Group {active.processGroup}</span>}
                      {active.exitCode !== null && <span>Exit code {active.exitCode}</span>}
                      {active.exitSignal && <span>{active.exitSignal}</span>}
                      <span title={active.launch.executable} className="executable"><Folder size={13} /> {active.launch.executable}</span>
                    </footer>
                  </> : <div className="terminal-empty">
                    <div className="empty-symbol"><TerminalSquare size={34} strokeWidth={1.5} /></div>
                    {listStatus.kind === 'error'
                      ? <>
                        <h3>Terminal list unavailable</h3>
                        <p role="alert" className="state-label failed">{listStatus.message}</p>
                      </>
                      : <>
                        <h3>{sessions.length ? 'Choose a terminal' : 'Open a terminal'}</h3>
                        <p>{sessions.length ? 'Select a terminal from the session list.' : 'Start an interactive shell in your home or a working directory.'}</p>
                      </>}
                    {desktop && <button className="secondary" disabled={busy} onClick={() => startDialog({ kind: 'create', pane })}>New terminal <ArrowRight size={16} /></button>}
                  </div>}
              </section>;
            })}
          </section>
        </div>
      </div>
    </main>
    {dialog && <dialog ref={dialogRef} aria-labelledby="dialog-title" onClose={() => { setDialog(null); setDialogError(''); }}
      onCancel={event => { if (busy) event.preventDefault(); }}>
      <form onSubmit={submit}>
        <div className="dialog-header"><h2 id="dialog-title">{dialogTitle}</h2><button type="button" className="icon-button" aria-label="Dismiss dialog" disabled={busy} onClick={() => dialogRef.current?.close()}><X size={18} /></button></div>
        {dialog.kind !== 'stop' && <label>Session name<input name="name" required maxLength={80} defaultValue={dialog.kind === 'rename' ? dialog.session.name : 'Shell'} /></label>}
        {dialog.kind === 'create' && <label>Working directory<input name="cwd" placeholder="Home directory" /></label>}
        {dialog.kind === 'stop' && <p>{dialog.session.scopeCleanupPending
          ? <>Retry stopping the remaining processes for {dialog.session.name}?</>
          : dialog.session.launch.kind === 'run'
            ? <>Cancel {dialog.session.name} and stop its processes?</>
            : <>Close {dialog.session.name} and stop its managed shell?</>}</p>}
        {dialogError && <p className="error" role="alert">{dialogError}</p>}
        <div className="dialog-actions">
          <button type="button" className="secondary" disabled={busy} onClick={() => dialogRef.current?.close()}>Cancel</button>
          <button type="submit" className={dialog.kind === 'stop' ? 'danger' : 'primary'} disabled={busy}>{dialog.kind === 'create' ? 'Create terminal' : dialog.kind === 'rename' ? 'Save name' : dialogTitle}</button>
        </div>
      </form>
    </dialog>}
  </div>;
}

createRoot(document.getElementById('root')!).render(<App />);
