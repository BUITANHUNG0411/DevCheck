import { useEffect, useRef, useState, type FormEvent } from 'react';
import { desktop, errorMessage, projectApi, type Project, type Session } from './terminal-api';

type Discovery = Awaited<ReturnType<typeof projectApi.discover>>;

export function Projects({ onLaunch }: { onLaunch: (session: Session) => void }) {
  const [projects, setProjects] = useState<Project[] | null>(null);
  const [discovery, setDiscovery] = useState<Discovery | null>(null);
  const [busy, setBusy] = useState(desktop);
  const [error, setError] = useState('');
  const mounted = useRef(false);

  async function run(action: () => Promise<void>) {
    setBusy(true);
    setError('');
    try {
      await action();
    } catch (failure) {
      setError(errorMessage(failure));
    } finally {
      setBusy(false);
    }
  }

  async function refresh() {
    setProjects(null);
    await run(async () => setProjects(await projectApi.list()));
  }

  useEffect(() => {
    mounted.current = true;
    if (desktop) void refresh();
    return () => { mounted.current = false; };
  }, []);

  function submit(event: FormEvent<HTMLFormElement>, action: (path: string) => Promise<void>) {
    event.preventDefault();
    const path = new FormData(event.currentTarget).get('path');
    if (typeof path === 'string') void run(() => action(path));
  }

  async function register(path: string) {
    await projectApi.register(path);
    setProjects(await projectApi.list());
  }

  if (!desktop) return <div className="panel">
    <p className="state-label unavailable">Local project registration is unavailable.</p>
  </div>;

  const registered = new Set(projects?.map(project => project.path));
  return <div className="project-workspace">
    <section className="panel project-panel" aria-labelledby="project-list-heading">
      <div className="project-actions">
        <h2 id="project-list-heading">Registered projects</h2>
        <button type="button" disabled={busy} onClick={() => void refresh()}>Refresh projects</button>
      </div>
      {error && <p role="alert">{error}</p>}
      {busy && <p role="status">{projects === null ? 'Loading projects…' : 'Working…'}</p>}
      {projects?.length === 0 && <p className="muted">No registered projects.</p>}
      {!!projects?.length && <ul className="project-paths">
        {projects.map(project => <li key={project.id}>
          <span>{project.path}</span>
          {project.available
            ? <button type="button" disabled={busy} aria-label={`Open terminal for ${project.path}`}
                onClick={() => void run(async () => {
                  let session: Session;
                  try {
                    session = await projectApi.launch(project.id);
                  } catch (failure) {
                    setProjects(await projectApi.list().catch(() => projects));
                    throw failure;
                  }
                  if (mounted.current) onLaunch(session);
                })}>Open terminal</button>
            : <span className="state-label unavailable">Directory unavailable</span>}
        </li>)}
      </ul>}
    </section>
    <section className="panel project-panel" aria-labelledby="project-register-heading">
      <h2 id="project-register-heading">Register a directory</h2>
      <form onSubmit={event => submit(event, register)}>
        <label>Project directory<input name="path" required maxLength={4095} placeholder="/home/you/project" /></label>
        <button className="primary" type="submit" disabled={busy}>Register project</button>
      </form>
    </section>
    <section className="panel project-panel" aria-labelledby="project-discover-heading">
      <h2 id="project-discover-heading">Discover projects</h2>
      <form onSubmit={event => submit(event, async path => {
        setDiscovery(null);
        setDiscovery(await projectApi.discover(path));
      })}>
        <label>Discovery root<input name="path" required maxLength={4095} placeholder="/home/you/projects" /></label>
        <button type="submit" disabled={busy}>Find directories</button>
      </form>
      {discovery?.truncated && <p role="status">Discovery reached its entry limit. Choose a narrower root to find more directories.</p>}
      {discovery?.paths.length === 0 && <p className="muted">No project directories found.</p>}
      {!!discovery?.paths.length && <ul className="project-paths">
        {discovery.paths.map(path => <li key={path}>
          <span>{path}</span>
          {registered.has(path) ? <span className="muted">Registered</span>
            : <button type="button" disabled={busy} aria-label={`Register ${path}`}
                onClick={() => void run(() => register(path))}>Register</button>}
        </li>)}
      </ul>}
    </section>
  </div>;
}
