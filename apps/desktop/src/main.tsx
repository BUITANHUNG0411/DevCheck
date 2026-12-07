import { ArrowRight, ChevronRight, CircleDot, Clock3, Folder, LayoutDashboard, Pencil, Plus, RotateCcw, Square, TerminalSquare, X } from 'lucide-react';
import { createRoot } from 'react-dom/client';
import { useCallback, useEffect, useRef, useState, type FormEvent } from 'react';
import { desktop, errorMessage, finished, terminalApi, type Session } from './terminal-api';
import { TerminalView } from './TerminalView';
import './styles.css';

type Dialog = 'create' | 'rename' | 'stop';

function App() {
  const [sessions, setSessions] = useState<Session[]>([]);
  const [activeId, setActiveId] = useState<string | null>(null);
  const [error, setError] = useState('');
  const [dialog, setDialog] = useState<Dialog | null>(null);
  const [busy, setBusy] = useState(false);
  const dialogRef = useRef<HTMLDialogElement>(null);
  const active = sessions.find(session => session.id === activeId);
  const liveSessions = sessions.filter(session => !finished(session.state));
  const history = sessions.filter(session => finished(session.state));

  const refresh = useCallback(async () => setSessions(await terminalApi.list()), []);

  useEffect(() => {
    let cancelled = false;
    let timer: ReturnType<typeof setTimeout>;
    async function poll() {
      try {
        const list = await terminalApi.list();
        if (!cancelled) setSessions(list);
      } catch (error) {
        if (!cancelled) setError(errorMessage(error));
      } finally {
        if (!cancelled) timer = setTimeout(() => void poll(), 700);
      }
    }
    void poll();
    return () => { cancelled = true; clearTimeout(timer); };
  }, []);

  useEffect(() => {
    if (!dialog || dialogRef.current?.open) return;
    dialogRef.current?.showModal();
  }, [dialog]);

  function select(session: Session) {
    setActiveId(session.id);
    setError('');
  }

  async function perform(action: () => Promise<void>) {
    setBusy(true);
    setError('');
    try {
      await action();
      dialogRef.current?.close();
      await refresh();
    } catch (error) {
      setError(errorMessage(error));
    } finally {
      setBusy(false);
    }
  }

  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const data = new FormData(event.currentTarget);
    void perform(async () => {
      if (dialog === 'create') {
        const session = await terminalApi.create(String(data.get('name')), String(data.get('cwd') ?? '').trim() || null);
        setSessions(current => [session, ...current.filter(value => value.id !== session.id)]);
        select(session);
      } else if (dialog === 'rename' && active) {
        await terminalApi.rename(active.id, String(data.get('name')));
      } else if (dialog === 'stop' && active) {
        await terminalApi.stop(active.id);
      }
    });
  }

  function startDialog(next: Dialog) {
    setError('');
    setDialog(next);
  }

  function openList(label: string, items: Session[]) {
    if (!items.length) return null;
    return <section className="session-list" aria-label={label}>
      <h3>{label}</h3>
      {items.map(session => <button key={session.id} className="session-row" aria-pressed={session.id === activeId} onClick={() => select(session)}>
        <TerminalSquare size={16} />
        <span>{session.name}</span>
        <i className={`state-dot ${session.state}`} aria-label={session.state} />
      </button>)}
    </section>;
  }

  const dialogTitle = dialog === 'create' ? 'New terminal' : dialog === 'rename' ? 'Rename terminal' : 'Close terminal';

  return <div className="app">
    <aside className="rail" aria-label="Workspace">
      <div className="brand"><div className="brand-mark"><TerminalSquare size={23} /></div><strong>DevDeck</strong></div>
      <div className="rail-section">
        <div className="section-title">Workspace</div>
        <div className="nav-current"><LayoutDashboard size={17} /> Overview <ChevronRight className="nav-arrow" size={15} /></div>
      </div>
      <div className="rail-section session-navigation">
        <div className="section-title">Terminals <button className="icon-button" aria-label="Create terminal" disabled={!desktop || busy} onClick={() => startDialog('create')}><Plus size={16} /></button></div>
        {!sessions.length && <p className="rail-empty">No terminal sessions</p>}
        {openList('Active sessions', liveSessions)}
        {openList('History', history)}
      </div>
      <div className="rail-footer"><CircleDot size={15} /> {desktop ? 'Local workspace' : 'Browser preview'}</div>
    </aside>
    <main>
      <header className="topbar"><span>Workspace</span><ChevronRight size={14} /><strong>Overview</strong></header>
      <div className="content">
        <section className="page-heading">
          <div><h1>Overview</h1><p>Manage your local terminal sessions.</p></div>
          <button className="primary" disabled={!desktop || busy} onClick={() => startDialog('create')}><Plus size={18} /> New terminal</button>
        </section>
        {error && !dialog && <div className="error" role="alert"><span>{error}</span><button className="icon-button" aria-label="Dismiss error" onClick={() => setError('')}><X size={16} /></button></div>}
        <div className="summary">
          <div><span className="summary-icon mint"><TerminalSquare size={19} /></span><div><span>Active sessions</span><strong>{liveSessions.length}</strong></div></div>
          <div><span className="summary-icon blue"><Clock3 size={19} /></span><div><span>Session history</span><strong>{history.length}</strong></div></div>
        </div>
        <section aria-label="Integrated terminal" className="workbench">
          <header className="workbench-header">
            <div><TerminalSquare size={18} /><h2>Terminal</h2>{active && <span className="selected-name">{active.name}</span>}</div>
            {active && <div>
              <button className="icon-button" aria-label="Rename terminal" disabled={busy} onClick={() => startDialog('rename')}><Pencil size={15} /></button>
              {finished(active.state)
                ? <button className="icon-button" aria-label="Restart terminal" disabled={busy} onClick={() => void perform(async () => select(await terminalApi.restart(active.id)))}><RotateCcw size={15} /></button>
                : <button className="icon-button" aria-label="Close terminal" disabled={busy} onClick={() => startDialog('stop')}><Square size={15} /></button>}
            </div>}
          </header>
          {active ? <>
            <TerminalView key={active.id} session={active} onError={setError} />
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
            <h3>{sessions.length ? 'Choose a terminal' : 'Open a terminal'}</h3>
            <p>{!desktop ? 'Launch the DevDeck desktop app to start a local shell.' : sessions.length ? 'Select a session in the sidebar to view it here.' : 'Start an interactive shell in your home or a working directory.'}</p>
            {desktop && <button className="secondary" disabled={busy} onClick={() => startDialog('create')}>New terminal <ArrowRight size={16} /></button>}
          </div>}
        </section>
      </div>
    </main>
    {dialog && <dialog ref={dialogRef} aria-labelledby="dialog-title" onClose={() => { setDialog(null); setError(''); }}
      onCancel={event => { if (busy) event.preventDefault(); }}>
      <form onSubmit={submit}>
        <div className="dialog-header"><h2 id="dialog-title">{dialogTitle}</h2><button type="button" className="icon-button" aria-label="Dismiss dialog" disabled={busy} onClick={() => dialogRef.current?.close()}><X size={18} /></button></div>
        {dialog !== 'stop' && <label>Session name<input name="name" autoFocus required maxLength={80} defaultValue={dialog === 'rename' ? active?.name : 'Shell'} /></label>}
        {dialog === 'create' && <label>Working directory<input name="cwd" placeholder="Home directory" /></label>}
        {dialog === 'stop' && <p>Close {active?.name} and stop its managed shell?</p>}
        {error && <p className="error" role="alert">{error}</p>}
        <div className="dialog-actions">
          <button type="button" className="secondary" disabled={busy} onClick={() => dialogRef.current?.close()}>Cancel</button>
          <button type="submit" className={dialog === 'stop' ? 'danger' : 'primary'} disabled={busy}>{dialog === 'create' ? 'Create terminal' : dialog === 'rename' ? 'Save name' : 'Close terminal'}</button>
        </div>
      </form>
    </dialog>}
  </div>;
}

createRoot(document.getElementById('root')!).render(<App />);
