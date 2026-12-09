import { useEffect, useState, type FormEvent } from 'react';
import {
  errorMessage, headlessApi,
  type AiProvider, type HeadlessApproval, type HeadlessAttempt, type Project,
} from './terminal-api';

const name = { codex: 'Codex', antigravity: 'Antigravity' };
const status: Record<HeadlessAttempt['state'], string> = {
  running: 'Running',
  succeeded: 'Completed',
  failed: 'Provider run failed',
  cancelled: 'Cancelled',
  interrupted: 'Interrupted. Prepare and approve a new run to retry.',
  denied: 'Provider or sandbox policy denied an action',
  invalidStream: 'Provider returned an invalid or incomplete stream',
  unavailable: 'Headless mode unavailable: containment could not be verified',
  timedOut: 'Timed out',
};

export function HeadlessRuns({ project }: { project: Project }) {
  const [provider, setProvider] = useState<AiProvider>('codex');
  const [approval, setApproval] = useState<HeadlessApproval | null>(null);
  const [attempts, setAttempts] = useState<HeadlessAttempt[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [historyError, setHistoryError] = useState('');
  const running = attempts.some(attempt => attempt.state === 'running');

  useEffect(() => {
    let active = true;
    let timer: ReturnType<typeof setTimeout>;
    async function refresh() {
      try {
        const result = await headlessApi.attempts(project.id);
        if (active) {
          setAttempts(result);
          setHistoryError('');
        }
      } catch (failure) {
        if (active) setHistoryError(errorMessage(failure));
      } finally {
        if (active) timer = setTimeout(() => void refresh(), 1000);
      }
    }
    void refresh();
    return () => {
      active = false;
      clearTimeout(timer);
    };
  }, [project.id]);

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

  function approve(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const prompt = new FormData(event.currentTarget).get('prompt');
    if (approval && typeof prompt === 'string') void run(async () => {
      await headlessApi.approve(approval.token, prompt);
      setApproval(null);
      setAttempts(await headlessApi.attempts(project.id));
    });
  }

  return <section className="panel project-panel" aria-labelledby="headless-heading">
    <h2 id="headless-heading">Headless runs</h2>
    <p className="muted">{project.path}</p>
    {error && <p role="alert">{error}</p>}
    {historyError && <p role="status">{historyError}</p>}
    {approval ? <form onSubmit={approve}>
      <p>Approval lets {name[approval.provider]} receive your prompt and files tracked at this commit.</p>
      <p><code>{approval.base}</code></p>
      <p>Approved destinations: {approval.upstreams.join(', ') || 'None (offline)'}</p>
      <label>Prompt<textarea name="prompt" required maxLength={16384} rows={4} /></label>
      <div className="project-actions">
        <button className="primary" type="submit" disabled={busy}>Approve and run</button>
        <button type="button" disabled={busy} onClick={() => void run(async () => {
          try {
            await headlessApi.cancel(approval.token);
          } finally {
            setApproval(null);
          }
        })}>Discard snapshot</button>
      </div>
    </form> : <div className="project-actions">
      <label>Provider <select value={provider} disabled={busy || running}
        onChange={event => setProvider(event.target.value === 'antigravity' ? 'antigravity' : 'codex')}>
        <option value="codex">Codex</option>
        <option value="antigravity">Antigravity</option>
      </select></label>
      <button type="button" disabled={busy || running}
        onClick={() => void run(async () => setApproval(await headlessApi.prepare(project.id, provider)))}>
        Prepare tracked snapshot
      </button>
    </div>}
    {attempts.length > 0 && <ul className="project-paths" aria-label="Headless attempt history">
      {attempts.map(attempt => <li key={attempt.id}>
        <span>{name[attempt.provider]} · <code>{attempt.base.slice(0, 12)}</code></span>
        <span role="status">{status[attempt.state]}</span>
        {attempt.state === 'running' && <button type="button" disabled={busy}
          onClick={() => void run(async () => {
            await headlessApi.cancel(attempt.id);
            setAttempts(await headlessApi.attempts(project.id));
          })}>Cancel run</button>}
      </li>)}
    </ul>}
  </section>;
}
