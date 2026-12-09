import { useEffect, useRef, useState, type FormEvent } from 'react';
import { errorMessage, runProfileApi, type Project, type RunProfile, type Session } from './terminal-api';

export function RunProfiles({ project, launchStarted, onLaunch }: { project: Project; launchStarted: () => number; onLaunch: (session: Session, launchStarted: number) => void }) {
  const [profiles, setProfiles] = useState<RunProfile[] | null>(null);
  const [selected, setSelected] = useState('');
  const [overrides, setOverrides] = useState<number[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const nextOverride = useRef(0);
  const mounted = useRef(false);
  const editing = profiles?.find(profile => profile.name === selected);

  useEffect(() => {
    mounted.current = true;
    let current = true;
    runProfileApi.list(project.id).then(
      result => { if (current) setProfiles(result); },
      failure => { if (current) setError(errorMessage(failure)); },
    );
    return () => { current = false; mounted.current = false; };
  }, [project.id]);

  async function perform(action: () => Promise<void>) {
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

  function save(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const data = new FormData(event.currentTarget);
    void perform(async () => {
      let args: unknown;
      try {
        args = JSON.parse(String(data.get('args')));
      } catch {
        throw new Error('Enter arguments as a JSON list of strings.');
      }
      if (!Array.isArray(args) || !args.every(arg => typeof arg === 'string')) {
        throw new Error('Enter arguments as a JSON list of strings.');
      }
      const name = String(data.get('name'));
      await runProfileApi.save(project.id, {
        name, args, executable: String(data.get('executable')), directory: String(data.get('directory')),
      });
      setProfiles(await runProfileApi.list(project.id));
      setSelected(name);
    });
  }

  function start(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!editing) return;
    const data = new FormData(event.currentTarget);
    const values = new Map<string, string>();
    for (const id of overrides) {
      const name = String(data.get(`key-${id}`));
      if (values.has(name)) {
        setError('Use each environment variable name once.');
        return;
      }
      values.set(name, String(data.get(`value-${id}`)));
    }
    setOverrides([]);
    void perform(async () => {
      const started = launchStarted();
      const session = await runProfileApi.start(project.id, editing.name, Object.fromEntries(values));
      if (mounted.current) onLaunch(session, started);
    });
  }

  return <section className="panel project-panel" aria-labelledby="run-profiles-heading">
    <h2 id="run-profiles-heading">Run profiles</h2>
    <p className="muted">{project.path}</p>
    {error && <p role="alert">{error}</p>}
    {profiles === null && !error && <p role="status">Loading run profiles…</p>}
    {profiles !== null && <>
      <label>Profile
        <select value={selected} disabled={busy} onChange={event => {
          setSelected(event.target.value);
          setOverrides([]);
          setError('');
        }}>
          <option value="">New profile</option>
          {profiles.map(profile => <option key={profile.name}>{profile.name}</option>)}
        </select>
      </label>
      <form key={selected} aria-label="Profile settings" onSubmit={save}>
        <label>Profile name<input name="name" required maxLength={80}
          defaultValue={editing?.name} readOnly={!!editing} /></label>
        <label>Executable path<input name="executable" required maxLength={4095}
          defaultValue={editing?.executable} placeholder="/usr/bin/cargo" /></label>
        <label>Arguments (JSON list)
          <textarea name="args" rows={2} maxLength={512 * 1024}
            defaultValue={JSON.stringify(editing?.args ?? [])} placeholder='["build", "--release"]' />
        </label>
        <label>Working subdirectory<input name="directory" maxLength={4095}
          defaultValue={editing?.directory} placeholder="Project root" /></label>
        <div className="project-actions">
          <button type="submit" disabled={busy}>Save profile</button>
          {editing && <button type="button" disabled={busy} onClick={() => void perform(async () => {
            await runProfileApi.remove(project.id, editing.name);
            setProfiles(await runProfileApi.list(project.id));
            setSelected('');
            setOverrides([]);
          })}>Delete profile</button>}
        </div>
      </form>
      {editing && <form aria-label="Run saved profile" onSubmit={start}>
        {!!overrides.length && <fieldset>
          <legend>Environment for this run</legend>
          {overrides.map((id, index) => <div key={id} className="project-actions">
            <label>Variable name<input name={`key-${id}`} required maxLength={128}
              pattern="[A-Za-z_][A-Za-z0-9_]*" /></label>
            <label>Value<input name={`value-${id}`} type="password" autoComplete="off"
              maxLength={16 * 1024} /></label>
            <button type="button" aria-label={`Remove override ${index + 1}`} disabled={busy}
              onClick={() => setOverrides(current => current.filter(key => key !== id))}>Remove</button>
          </div>)}
        </fieldset>}
        <div className="project-actions">
          <button type="button" disabled={busy || overrides.length === 64}
            onClick={() => {
              const id = nextOverride.current++;
              setOverrides(current => [...current, id]);
            }}>Add environment override</button>
          <button className="primary" type="submit" disabled={busy}>Run profile</button>
        </div>
      </form>}
    </>}
  </section>;
}
