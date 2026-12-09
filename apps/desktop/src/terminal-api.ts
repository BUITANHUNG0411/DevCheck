import { invoke, isTauri } from '@tauri-apps/api/core';

export type SessionState = 'creating' | 'starting' | 'running' | 'exited' | 'failed' | 'terminating' | 'terminated' | 'detached' | 'lost';

export interface Session {
  id: string;
  name: string;
  launch: { executable: string; args: string[]; cwd: string; kind: 'shell' | 'agent' | 'run' | 'interactiveAi'; projectId: string | null; agentId: string | null };
  state: SessionState;
  pid: number | null;
  processGroup: number | null;
  createdAt: number;
  lastActivity: number;
  exitCode: number | null;
  exitSignal: string | null;
  error: string | null;
  scopeCleanupPending?: boolean;
}

export const desktop = isTauri();

export function decodeTerminalFrame(payload: ArrayBuffer | number[]) {
  // Tauri's postMessage transport can return raw bytes as a JSON array.
  let bytes = payload;
  if (Array.isArray(payload)) {
    for (const byte of payload) {
      if (!Number.isInteger(byte) || byte < 0 || byte > 255) {
        throw new Error('Terminal returned an invalid output frame');
      }
    }
    bytes = Uint8Array.from(payload).buffer;
  }
  if (!(bytes instanceof ArrayBuffer) || bytes.byteLength < 9) {
    throw new Error('Terminal returned an invalid output frame');
  }
  const header = new DataView(bytes, 0, 9);
  const finished = header.getUint8(8);
  const offset = Number(header.getBigUint64(0, true));
  if (finished > 1 || !Number.isSafeInteger(offset + (bytes.byteLength - 9))) {
    throw new Error('Terminal returned an invalid output frame');
  }
  return {
    offset,
    finished: finished === 1,
    bytes: new Uint8Array(bytes, 9),
  };
}

export const finished = (state: SessionState) => ['exited', 'failed', 'terminated', 'lost'].includes(state);

export const terminalApi = {
  list: () => desktop ? invoke<Session[]>('terminal_list') : Promise.resolve([]),
  historyPage: (after: Session | null = null) => invoke<Session[]>('terminal_history', { after }),
  create: (name: string, cwd: string | null) => invoke<Session>('terminal_create', { name, cwd }),
  rename: (id: string, name: string) => invoke<void>('terminal_rename', { id, name }),
  restart: (id: string) => invoke<Session>('terminal_restart', { id }),
  stop: (id: string) => invoke<void>('terminal_stop', { id }),
  input: (id: string, bytes: Uint8Array) => invoke<void>('terminal_input', { id, bytes: Array.from(bytes) }),
  resize: (id: string, cols: number, rows: number) => invoke<void>('terminal_resize', { id, cols, rows }),
  async read(id: string, offset: number) {
    const bytes = await invoke<ArrayBuffer | number[]>('terminal_read', { id, offset });
    return decodeTerminalFrame(bytes);
  },
};

export type NowPlaying =
  | { kind: 'unavailable' }
  | { kind: 'ready'; track: { player: string; title: string; artist: string; state: 'playing' | 'paused' | 'stopped' } | null };

export const mediaApi = {
  nowPlaying: () => desktop
    ? invoke<NowPlaying>('media_now_playing')
    : Promise.resolve<NowPlaying>({ kind: 'unavailable' }),
};

export const errorMessage = (error: unknown) => error instanceof Error ? error.message : String(error);

export interface Project {
  id: string;
  path: string;
  available: boolean;
}

export interface GitChange {
  kind: 'tracked' | 'conflicted' | 'untracked';
  code: string;
  path: number[];
  originalPath: number[] | null;
}

export type GitInspection =
  | { kind: 'notRepository' | 'directoryUnavailable' | 'repositoryChanged' | 'unstableObservation' | 'timedOut' | 'outputLimit' | 'failed' }
  | { kind: 'ready'; status: {
      head: { kind: 'branch' | 'unborn'; branch: string } | { kind: 'detached'; commit: string };
      upstream: { branch: string; ahead: number | null; behind: number | null } | null;
      changes: GitChange[];
    } };

export const projectApi = {
  list: () => invoke<Project[]>('project_list'),
  register: (path: string) => invoke<Project>('project_register', { path }),
  discover: (root: string) => invoke<{ paths: string[]; truncated: boolean }>('project_discover', { root }),
  gitStatus: (id: string) => invoke<GitInspection>('project_git_status', { id }),
  launch: (id: string) => invoke<Session>('project_launch', { id }),
};

export type AiProvider = 'codex' | 'antigravity';

export type AiCli = { provider: AiProvider; pathWarning?: string } & (
  | { status: 'available'; executable: string }
  | { status: 'unavailable' | 'incompatible' }
);

export const aiCliApi = {
  discover: () => invoke<AiCli[]>('ai_cli_discover'),
  launch: (project: string, provider: AiProvider) => invoke<Session>('ai_cli_launch', { project, provider }),
};

export interface RunProfile {
  name: string;
  executable: string;
  args: string[];
  directory: string;
}

export const runProfileApi = {
  list: (project: string) => invoke<RunProfile[]>('run_profile_list', { project }),
  save: (project: string, profile: RunProfile) => invoke<void>('run_profile_save', { project, profile }),
  remove: (project: string, name: string) => invoke<void>('run_profile_delete', { project, name }),
  start: (project: string, name: string, environment: Record<string, string>) =>
    invoke<Session>('run_profile_start', { project, name, environment }),
};

export interface FocusStatus {
  timer: {
    id: string;
    projectPath: string | null;
    remainingMs: number;
    paused: boolean;
  } | null;
  checkpointError: boolean;
}

export interface FocusRecord {
  id: string;
  projectPath: string | null;
  startedUtcMs: number;
  status: 'completed' | 'interrupted';
  elapsedMs: number;
}

export interface FocusTotal {
  period: string;
  today: boolean;
  projectPath: string | null;
  elapsedMs: number;
  sessions: number;
}

export type FocusAction = 'pause' | 'resume' | 'finish' | 'discard';

export const focusApi = {
  status: () => invoke<FocusStatus>('focus_status'),
  start: (minutes: number, project: string | null) => invoke<FocusStatus>('focus_start', { minutes, project }),
  change: (id: string, action: FocusAction) => invoke<FocusStatus>('focus_change', { id, action }),
  history: (before: string | null) => invoke<FocusRecord[]>('focus_history', { before }),
  statistics: () => invoke<FocusTotal[]>('focus_statistics'),
};

export interface HeadlessApproval {
  token: string;
  project: string;
  path: string;
  provider: AiProvider;
  base: string;
  upstreams: string[];
  task?: string;
}

export interface HeadlessAttempt {
  taskId?: string;
  id: string;
  provider: AiProvider;
  base: string;
  state: 'queued' | 'running' | 'succeeded' | 'failed' | 'cancelled' | 'interrupted'
    | 'denied' | 'invalidStream' | 'unavailable' | 'timedOut';
}

export interface HeadlessTask {
  id: string;
  name: string;
  state: 'pending' | 'queued' | 'approvalRequired' | 'running' | 'failed' | 'cancelled'
    | 'interrupted' | 'produced' | 'applied';
  ready: boolean;
  dependencies: string[];
}

export interface HeadlessPatch {
  attempt: string;
  base: string;
  digest: string;
  state: 'ready' | 'applying' | 'applied' | 'rejected' | 'interrupted';
  reason: string;
  patch: string;
}

export const headlessApi = {
  prepare: (project: string, provider: AiProvider, task: string | null = null) =>
    invoke<HeadlessApproval>('headless_prepare', { project, provider, task }),
  approve: (token: string, prompt: string) => invoke<string>('headless_approve', { token, prompt }),
  cancel: (handle: string) => invoke<void>('headless_cancel', { handle }),
  attempts: (project: string) => invoke<HeadlessAttempt[]>('headless_attempts', { project }),
  tasks: (project: string) => invoke<HeadlessTask[]>('headless_tasks', { project }),
  saveTask: (project: string, task: string | null, name: string, dependencies: string[]) =>
    invoke<string>('headless_task_save', { project, task, name, dependencies }),
  cancelTask: (project: string, task: string) => invoke<void>('headless_task_cancel', { project, task }),
  patch: (project: string, attempt: string) => invoke<HeadlessPatch>('headless_patch', { project, attempt }),
  applyPatch: (project: string, attempt: string, digest: string) =>
    invoke<void>('headless_patch_apply', { project, attempt, digest }),
};
