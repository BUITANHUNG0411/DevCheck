import { useEffect, useRef, useState, type FormEvent } from 'react';
import { aiCliApi, desktop, errorMessage, projectApi, type AiCli, type GitChange, type GitInspection, type Project, type Session } from './terminal-api';

import { RunProfiles } from './RunProfiles';
import { HeadlessRuns } from './HeadlessRuns';

type Discovery = Awaited<ReturnType<typeof projectApi.discover>>;

const aiNames = { codex: 'Codex', antigravity: 'Antigravity' };

const gitMessages = {
  notRepository: 'No Git working tree is rooted at this directory.',
  directoryUnavailable: 'Project directory is unavailable.',
  repositoryChanged: 'Repository changed during inspection.',
  unstableObservation: 'Could not get a stable Git branch after two attempts.',
  timedOut: 'Git status timed out.',
  outputLimit: 'Git status exceeded the output limit.',
  failed: 'Could not inspect this project with Git.',
};

const gitChangeNames: Record<string, string> = {
  A: 'added', M: 'modified', D: 'deleted', R: 'renamed', C: 'copied', T: 'type changed',
};

function gitChangeLabel(change: GitChange) {
  if (change.kind === 'untracked') return 'Untracked';
  if (change.kind === 'conflicted') return 'Conflicted';
  const [index, worktree] = change.code;
  return [
    index !== '.' && `Staged (${gitChangeNames[index] ?? index})`,
    worktree !== '.' && `Unstaged (${gitChangeNames[worktree] ?? worktree})`,
  ].filter(Boolean).join(', ');
}

const pathDecoder = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true });

function gitPath(bytes: number[]) {
  try {
    return JSON.stringify(pathDecoder.decode(Uint8Array.from(bytes)));
  } catch {
    return `"${bytes.map(byte => byte >= 32 && byte < 127
      ? JSON.stringify(String.fromCharCode(byte)).slice(1, -1)
      : `\\x${byte.toString(16).padStart(2, '0')}`).join('')}"`;
  }
}

function ProjectGitStatus({ result }: { result: GitInspection }) {
  if (result.kind !== 'ready') return <p role="status">{gitMessages[result.kind]}</p>;
  const { head, upstream, changes } = result.status;
  const branch = head.kind === 'detached' ? `Detached HEAD at ${head.commit.slice(0, 12)}`
    : head.kind === 'unborn' ? `${head.branch} (unborn branch)` : head.branch;
  return <>
    <p role="status">{branch} · {changes.length ? `${changes.length} changed ${changes.length === 1 ? 'path' : 'paths'}` : 'Clean'}</p>
    <p>{upstream ? <>Upstream <bdi>{upstream.branch}</bdi> · {
      upstream.ahead === null || upstream.behind === null ? 'Divergence unavailable'
        : `Ahead ${upstream.ahead}, behind ${upstream.behind}`}</> : 'No upstream'}</p>
    {changes.length > 0 && <ul className="project-git-changes" aria-label="Changed files">
      {changes.map((change, index) => <li key={index}>
        {gitChangeLabel(change)}{' '}
        {change.originalPath && <><code><bdi>{gitPath(change.originalPath)}</bdi></code> → </>}
        <code><bdi>{gitPath(change.path)}</bdi></code>
      </li>)}
    </ul>}
  </>;
}

export function Projects({ launchStarted, onLaunch }: { launchStarted: () => number; onLaunch: (session: Session, launchStarted: number) => void }) {
  const [projects, setProjects] = useState<Project[] | null>(null);
  const [discovery, setDiscovery] = useState<Discovery | null>(null);
  const [git, setGit] = useState<{ path: string; result: GitInspection } | null>(null);
  const [headlessProjectId, setHeadlessProjectId] = useState('');
  const [profileProjectId, setProfileProjectId] = useState('');
  const [ai, setAi] = useState<{ project: string; tools: AiCli[] } | null>(null);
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
    setGit(null);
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

  const profileProject = projects?.find(project => project.id === profileProjectId && project.available);
  const headlessProject = projects?.find(project => project.id === headlessProjectId);
  const aiProject = projects?.find(project => project.id === ai?.project && project.available);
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
                  const started = launchStarted();
                  try {
                    session = await projectApi.launch(project.id);
                  } catch (failure) {
                    setProjects(await projectApi.list().catch(() => projects));
                    throw failure;
                  }
                  if (mounted.current) onLaunch(session, started);
                })}>Open terminal</button>
            : <span className="state-label unavailable">Directory unavailable</span>}
          {project.available && <button type="button" disabled={busy} aria-label={`Git status for ${project.path}`}
            onClick={() => void run(async () => {
              setGit(null);
              const result = await projectApi.gitStatus(project.id);
              if (mounted.current) setGit({ path: project.path, result });
            })}>Git status</button>}
          {project.available && <button type="button" disabled={busy}
            aria-label={`Run profiles for ${project.path}`} aria-pressed={profileProjectId === project.id}
            onClick={() => setProfileProjectId(project.id)}>Run profiles</button>}
          <button type="button" disabled={busy}
            aria-label={`Headless runs for ${project.path}`} aria-pressed={headlessProjectId === project.id}
            onClick={() => setHeadlessProjectId(project.id)}>Headless runs</button>
          {project.available && <button type="button" disabled={busy}
            aria-label={`AI CLIs for ${project.path}`} aria-pressed={aiProject?.id === project.id}
            onClick={() => void run(async () => {
              setAi(null);
              setAi({ project: project.id, tools: await aiCliApi.discover() });
            })}>AI CLIs</button>}
        </li>)}
      </ul>}
      {git && <section aria-labelledby="project-git-heading">
        <h3 id="project-git-heading">Git status for {git.path}</h3>
        <ProjectGitStatus result={git.result} />
      </section>}
    </section>
    {ai && aiProject && <section className="panel project-panel" aria-labelledby="ai-cli-heading">
      <h2 id="ai-cli-heading">Interactive AI CLIs</h2>
      <p className="muted">{aiProject.path}</p>
      <p>Use the terminal to sign in if required and answer the CLI’s permission prompts.</p>
      {ai.tools[0]?.pathWarning && <p className="muted">{ai.tools[0].pathWarning}</p>}
      <ul className="project-paths">
        {ai.tools.map(tool => <li key={tool.provider}>
          <span>{aiNames[tool.provider]}</span>
          {tool.status === 'available' ? <>
            <code>{tool.executable}</code>
            <button type="button" disabled={busy} onClick={() => void run(async () => {
              const started = launchStarted();
              const session = await aiCliApi.launch(aiProject.id, tool.provider);
              if (mounted.current) onLaunch(session, started);
            })}>Launch {aiNames[tool.provider]}</button>
          </> : <span className="state-label unavailable">
            {tool.status === 'unavailable' ? 'Unavailable' : 'No usable executable'}
          </span>}
        </li>)}
      </ul>
    </section>}
    {headlessProject && <HeadlessRuns key={headlessProject.id} project={headlessProject} />}
    {profileProject && <RunProfiles key={profileProject.id} project={profileProject} launchStarted={launchStarted} onLaunch={onLaunch} />}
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
