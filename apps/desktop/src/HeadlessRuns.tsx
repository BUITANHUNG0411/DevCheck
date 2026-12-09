import { useEffect, useRef, useState, type FormEvent } from 'react';
import {
  errorMessage, headlessApi,
  type AiProvider, type HeadlessApproval, type HeadlessAttempt, type HeadlessPatch, type HeadlessTask, type Project,
} from './terminal-api';
import { ADMITTED_NOTICE, EXPIRED_NOTICE, type ApprovalPhase, canDiscard, phaseAfterApprove, phaseAfterDiscard } from './headlessApproval';

const name = { codex: 'Codex', antigravity: 'Antigravity' };
const status: Record<HeadlessAttempt['state'], string> = {
  queued: 'Queued',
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

const patchStatus: Record<HeadlessPatch['state'], string> = {
  ready: 'Ready to apply. Review the diff, then apply it to the project.',
  applying: 'Applying',
  applied: 'Applied to the working tree. Nothing was committed.',
  rejected: 'Rejected. This attempt cannot be applied.',
  interrupted: 'Interrupted while applying. Inspect the working tree before retrying.',
};

const taskStatus: Record<HeadlessTask['state'], string> = {
  pending: 'Waiting for applied prerequisites',
  queued: 'Queued',
  approvalRequired: 'Fresh approval required',
  running: 'Running',
  failed: 'Failed',
  cancelled: 'Cancelled',
  interrupted: 'Interrupted',
  produced: 'Result produced. Waiting for integration.',
  applied: 'Applied',
};

export function HeadlessRuns({ project }: { project: Project }) {
  const [provider, setProvider] = useState<AiProvider>('codex');
  const heldToken = useRef<string | null>(null);
  const [approval, setApproval] = useState<HeadlessApproval | null>(null);
  function hold(next: HeadlessApproval | null) {
    heldToken.current = next?.token ?? null;
    setApproval(next);
  }
  const [attempts, setAttempts] = useState<HeadlessAttempt[]>([]);
  const [tasks, setTasks] = useState<HeadlessTask[]>([]);
  const [editing, setEditing] = useState<string | null>(null);
  const [taskName, setTaskName] = useState('');
  const [dependencies, setDependencies] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  const [phase, setPhase] = useState<ApprovalPhase>('none');
  const approving = phase === 'submitting';
  const [review, setReview] = useState<HeadlessPatch | null>(null);
  const [error, setError] = useState('');
  const [historyError, setHistoryError] = useState('');

  useEffect(() => {
    let active = true;
    let timer: ReturnType<typeof setTimeout>;
    async function refresh() {
      try {
        const [history, scheduled] = await Promise.all([
          headlessApi.attempts(project.id), headlessApi.tasks(project.id),
        ]);
        if (active) {
          setAttempts(history);
          setTasks(scheduled);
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

  function editTask(task: HeadlessTask | null) {
    setEditing(task?.id ?? null);
    setTaskName(task?.name ?? '');
    setDependencies(task?.dependencies ?? []);
  }

  function saveTask(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    void run(async () => {
      await headlessApi.saveTask(project.id, editing, taskName, dependencies);
      editTask(null);
      setTasks(await headlessApi.tasks(project.id));
    });
  }

  async function prepare(task: string | null) {
    await run(async () => {
      hold(await headlessApi.prepare(project.id, provider, task));
      setPhase('prepared');
    });
  }

  function approve(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const prompt = new FormData(event.currentTarget).get('prompt');
    if (approval && typeof prompt === 'string' && phase !== 'submitting') void submitApproval(approval, prompt);
  }

  async function submitApproval(snapshot: HeadlessApproval, prompt: string) {
    setPhase('submitting');
    setError('');
    let failure: string | null = null;
    try {
      await headlessApi.approve(snapshot.token, prompt);
    } catch (reason) {
      failure = errorMessage(reason);
    }
    if (heldToken.current !== snapshot.token) {
      // The form has moved on to a newer snapshot; only History still matters.
      if (failure === null) {
        try {
          setAttempts(await headlessApi.attempts(project.id));
          setTasks(await headlessApi.tasks(project.id));
        } catch (refreshFailure) {
          // Ignore: a stale refresh failure must not touch the newer snapshot's form.
        }
      }
      return;
    }
    const next = phaseAfterApprove(failure);
    setPhase(next);
    if (next === 'admitted') {
      hold(null);
      try {
        setAttempts(await headlessApi.attempts(project.id));
        setTasks(await headlessApi.tasks(project.id));
      } catch (refreshFailure) {
        setError(errorMessage(refreshFailure));
      }
    } else if (next === 'expired') {
      hold(null);
      setError(EXPIRED_NOTICE);
    } else {
      setError(failure ?? '');
    }
  }

  async function discard(snapshot: HeadlessApproval) {
    setBusy(true);
    setError('');
    let failure: string | null = null;
    try {
      await headlessApi.cancel(snapshot.token);
    } catch (reason) {
      failure = errorMessage(reason);
    } finally {
      setBusy(false);
    }
    if (heldToken.current !== snapshot.token) {
      if (failure === null) {
        try {
          setAttempts(await headlessApi.attempts(project.id));
        } catch (refreshFailure) {
          // Ignore: a stale refresh failure must not touch the newer snapshot's form.
        }
      }
      return;
    }
    const scheduled = !!snapshot.task;
    const next = phaseAfterDiscard(failure, scheduled);
    setPhase(next);
    if (next === 'none' || next === 'expired') hold(null);
    if (next === 'expired') setError(EXPIRED_NOTICE);
    else if (next === 'admitted') {
      hold(null);
      setError(ADMITTED_NOTICE);
      try {
        setAttempts(await headlessApi.attempts(project.id));
      } catch (refreshFailure) {
        setError(errorMessage(refreshFailure));
      }
    } else if (failure !== null) setError(failure);
  }

  async function openReview(attempt: HeadlessAttempt) {
    await run(async () => setReview(await headlessApi.patch(project.id, attempt.id)));
  }

  // The apply call sends the digest of the diff shown here; the backend refuses any other.
  async function applyReview(shown: HeadlessPatch) {
    await run(async () => {
      await headlessApi.applyPatch(project.id, shown.attempt, shown.digest);
      setReview(await headlessApi.patch(project.id, shown.attempt));
      setAttempts(await headlessApi.attempts(project.id));
    });
  }

  return <section className="panel project-panel" aria-labelledby="headless-heading" data-approval-phase={phase}>
    <h2 id="headless-heading">Headless runs</h2>
    <p className="muted">{project.path}</p>
    {error && <p role="alert">{error}</p>}
    {historyError && <p role="status">{historyError}</p>}
    {approval ? <form onSubmit={approve}>
      <p>Approval lets {name[approval.provider]} receive your prompt and files tracked at this commit.</p>
      <p><code>{approval.base}</code></p>
      <p>Approved destinations: {approval.upstreams.join(', ') || 'None (offline)'}</p>
      <label>Prompt<textarea name="prompt" required maxLength={16384} rows={4} readOnly={approving} /></label>
      <div className="project-actions">
        <button className="primary" type="submit" disabled={busy || approving}>{approval.task ? 'Approve and queue' : 'Approve and run'}</button>
        <button type="button" disabled={busy || !canDiscard(phase, !!approval.task)}
          onClick={() => void discard(approval)}>Discard snapshot</button>
      </div>
    </form> : <div className="project-actions">
      <label>Provider <select value={provider} disabled={busy || approving}
        onChange={event => setProvider(event.target.value === 'antigravity' ? 'antigravity' : 'codex')}>
        <option value="codex">Codex</option>
        <option value="antigravity">Antigravity</option>
      </select></label>
      <button type="button" disabled={busy || approving}
        onClick={() => void prepare(null)}>
        Prepare tracked snapshot
      </button>
    </div>}
    <h3>Scheduled tasks</h3>
    <form onSubmit={saveTask}>
      <label>Task name <input name="taskName" required maxLength={120} value={taskName}
        onChange={event => setTaskName(event.target.value)} /></label>
      {tasks.some(task => task.id !== editing) && <label>Prerequisites
        <select name="prerequisites" multiple value={dependencies} onChange={event => {
          setDependencies(Array.from(event.currentTarget.selectedOptions, option => option.value));
        }}>
          {tasks.filter(task => task.id !== editing).map(task =>
            <option key={task.id} value={task.id}>{task.name} (#{task.id})</option>)}
        </select>
      </label>}
      <div className="project-actions">
        <button type="submit" disabled={busy || approving || !!approval}>{editing ? 'Save task' : 'Add task'}</button>
        {editing && <button type="button" onClick={() => editTask(null)}>Stop editing</button>}
      </div>
    </form>
    {tasks.length > 0 && <ul className="project-paths" aria-label="Scheduled tasks">
      {tasks.map(task => <li key={task.id}>
        <span>{task.name} (#{task.id})</span>
        {task.dependencies.length > 0 && <span>Prerequisites: {task.dependencies.map(id => `#${id}`).join(', ')}</span>}
        <span role="status">{task.state === 'pending' && task.ready ? 'Ready for approval' : taskStatus[task.state]}</span>
        {task.ready && <button type="button" disabled={busy || approving || !!approval}
          onClick={() => void prepare(task.id)}>
          {task.state === 'failed' || task.state === 'interrupted' || task.state === 'cancelled'
            ? 'Prepare retry' : 'Prepare task snapshot'}
        </button>}
        {task.state === 'pending' && <button type="button" disabled={busy || approving || !!approval}
          onClick={() => editTask(task)}>Edit task</button>}
        {['pending', 'queued', 'approvalRequired', 'running'].includes(task.state) &&
          <button type="button" disabled={busy} onClick={() => void run(async () => {
            await headlessApi.cancelTask(project.id, task.id);
            if (approval?.task === task.id) hold(null);
            setTasks(await headlessApi.tasks(project.id));
          })}>Cancel task</button>}
      </li>)}
    </ul>}
    {attempts.length > 0 && <ul className="project-paths" aria-label="Headless attempt history">
      {attempts.map(attempt => <li key={attempt.id}>
        <span>{name[attempt.provider]} · <code>{attempt.base.slice(0, 12)}</code></span>
        {attempt.taskId && <span>Task #{attempt.taskId}</span>}
        <span role="status">{status[attempt.state]}</span>
        {(attempt.state === 'queued' || attempt.state === 'running') && !attempt.taskId && <button type="button" disabled={busy}
          onClick={() => void run(async () => {
            await headlessApi.cancel(attempt.id);
            setAttempts(await headlessApi.attempts(project.id));
          })}>Cancel run</button>}
        {attempt.state === 'succeeded' && <button type="button" disabled={busy || approving}
          onClick={() => void openReview(attempt)}>Review diff</button>}
      </li>)}
    </ul>}
    {review && <section className="project-panel" aria-labelledby="patch-review-heading">
      <h3 id="patch-review-heading">Reviewed diff for attempt {review.attempt}</h3>
      <p role="status">{patchStatus[review.state]}</p>
      {review.reason && (review.state === 'rejected' || review.state === 'interrupted') && <p>{review.reason}</p>}
      {review.patch && <pre tabIndex={0} aria-label="Reviewed diff">{review.patch}</pre>}
      {review.state === 'ready' && <>
        <p>Digest: <code>{review.digest}</code></p>
        <button type="button" className="primary" disabled={busy || approving}
          onClick={() => void applyReview(review)}>Apply reviewed diff</button>
      </>}
      <button type="button" disabled={busy} onClick={() => setReview(null)}>Close review</button>
    </section>}
  </section>;
}
