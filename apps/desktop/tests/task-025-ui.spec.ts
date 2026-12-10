import { expect, test as base, type Page } from '@playwright/test';
import { build } from 'vite';
import type { Session } from '../src/terminal-api';

const appUrl = 'http://devdeck.test/';
const test = base.extend<{}, { assets: Map<string, { body: string; contentType: string }> }>({
  assets: [async ({}, use) => {
    const result = await build({ configLoader: 'runner', build: { write: false } });
    const assets = new Map<string, { body: string; contentType: string }>();
    for (const bundle of Array.isArray(result) ? result : [result]) {
      if (!('output' in bundle)) continue;
      for (const file of bundle.output) {
        const contentType = file.type === 'chunk' ? 'text/javascript'
          : file.fileName.endsWith('.css') ? 'text/css' : 'text/html';
        assets.set('/' + file.fileName, {
          contentType,
          body: file.type === 'chunk' ? file.code : String(file.source),
        });
      }
    }
    await use(assets);
  }, { scope: 'worker' }],
});

test.beforeEach(async ({ page, assets }) => {
  // Serve the production bundle inside Playwright so the tests need no HTTP listener.
  await page.route('**/*', async route => {
    const url = new URL(route.request().url());
    const asset = assets.get(url.pathname === '/' ? '/index.html' : url.pathname);
    if (url.origin === new URL(appUrl).origin && asset) await route.fulfill(asset);
    else await route.abort();
  });
});

type MockCall = { command: string; args: Record<string, unknown> };
interface TaskMock {
  calls: MockCall[];
  history: Session[];
  failHistory: boolean;
  deferCreate: boolean;
  pendingCreate: boolean;
  releaseCreate?: () => void;
  deferFocusHistory: boolean;
  releaseFocusHistory?: () => void;
  holdLists: boolean;
  listCallsAtLaunch: number;
  deferRead: boolean;
  releaseRead?: () => void;
  gate?: Promise<void>;
  openLists?: () => void;
}
type WindowWithMock = typeof window & { task025: TaskMock };

function session(id: string, name: string, state: Session['state'] = 'running', createdAt = 0): Session {
  return {
    id, name, state,
    launch: { executable: '/bin/sh', args: [], cwd: '/workspace', kind: 'shell', projectId: null, agentId: null },
    pid: null, processGroup: null, createdAt, lastActivity: 0, exitCode: null, exitSignal: null, error: null,
  };
}

interface MockConfig {
  sessions: Session[];
  history: Session[];
  retainedOutput?: string;
  focusHistory?: unknown[];
  projects?: { id: string; path: string; available: boolean }[];
}

// Mocks the Tauri commands these regressions touch, so the production bundle runs without a host process.
async function installMock(page: Page, config: MockConfig) {
  await page.addInitScript((config: MockConfig) => {
    const sessions = config.sessions;
    const mock: TaskMock = {
      calls: [], history: config.history, failHistory: false, deferCreate: false, pendingCreate: false,
      deferFocusHistory: false, holdLists: false, listCallsAtLaunch: 0, deferRead: false,
    };
    let timer: { id: string; projectPath: null; remainingMs: number; paused: boolean } | null = null;
    const frame = (text: string) => {
      const bytes = new TextEncoder().encode(text);
      const buffer = new Uint8Array(9 + bytes.length);
      buffer[8] = 1;
      buffer.set(bytes, 9);
      return buffer.buffer;
    };
    Object.assign(window, {
      isTauri: true,
      task025: mock,
      __TAURI_INTERNALS__: {
        invoke: async (command: string, args: Record<string, any> = {}) => {
          mock.calls.push({ command, args });
          switch (command) {
            case 'terminal_list':
              if (mock.holdLists) await (mock.gate ??= new Promise<void>(resolve => { mock.openLists = resolve; }));
              return structuredClone(sessions);
            case 'terminal_create': {
              const created = { ...sessions[0], id: 'fresh', name: args.name ?? 'Shell', state: 'running' as const };
              sessions.push(created);
              if (mock.deferCreate) {
                mock.deferCreate = false;
                mock.pendingCreate = true;
                await new Promise<void>(resolve => { mock.releaseCreate = resolve; });
                mock.pendingCreate = false;
                // The launch reply can describe the session before the list reports its later state.
                return { ...created, state: 'starting' as const };
              }
              return created;
            }
            case 'terminal_history': {
              if (mock.failHistory) {
                mock.failHistory = false;
                throw new Error('History unavailable');
              }
              const list = mock.history;
              const start = args.after ? list.findIndex(item => item.id === (args.after as Session).id) + 1 : 0;
              if (args.after && start === 0) return [];
              return list.slice(start, start + 50);
            }
            case 'terminal_read':
              if (mock.deferRead) {
                mock.deferRead = false;
                await new Promise<void>(resolve => { mock.releaseRead = resolve; });
              }
              return frame(config.retainedOutput ?? `Output for ${args.id}\r\n`);
            case 'terminal_resize':
            case 'terminal_input':
            case 'terminal_stop':
              return;
            case 'media_now_playing': return { kind: 'unavailable' };
            case 'project_list': return config.projects ?? [];
            case 'project_launch': {
              const created = { ...sessions[0], id: 'fresh', name: 'Project shell', state: 'running' as const };
              sessions.push(created);
              if (mock.deferCreate) {
                mock.deferCreate = false;
                mock.pendingCreate = true;
                mock.listCallsAtLaunch = mock.calls.filter(call => call.command === 'terminal_list').length;
                await new Promise<void>(resolve => { mock.releaseCreate = resolve; });
                mock.pendingCreate = false;
                return { ...created, state: 'starting' as const };
              }
              return created;
            }
            case 'focus_status': return { timer, checkpointError: false };
            case 'focus_start':
              timer = { id: '1', projectPath: null, remainingMs: 60_000, paused: false };
              return { timer, checkpointError: false };
            case 'focus_history': {
              const list = (config.focusHistory ?? []) as { id: string }[];
              if (!args.before && mock.deferFocusHistory) {
                mock.deferFocusHistory = false;
                await new Promise<void>(resolve => { mock.releaseFocusHistory = resolve; });
              }
              const start = args.before ? list.findIndex(item => item.id === args.before) + 1 : 0;
              return list.slice(start, start + 50);
            }
            case 'focus_statistics': return [];
            default: throw new Error('Unexpected command: ' + command);
          }
        },
      },
    });
  }, config);
  await page.goto(appUrl);
}

async function openTerminal(page: Page) {
  await page.getByRole('navigation', { name: 'Workspace' }).getByRole('button', { name: 'Terminal', exact: true }).click();
}

const callCount = (page: Page, command: string) => page.evaluate(
  (command: string) => (window as WindowWithMock).task025.calls.filter(call => call.command === command).length,
  command,
);

test('BL-025 a starting launch reply cannot regress a newer polled snapshot', async ({ page }) => {
  await installMock(page, { sessions: [session('alpha', 'Alpha')], history: [] });
  await openTerminal(page);
  await page.getByRole('button', { name: /Alpha/ }).click();
  await page.evaluate(() => { (window as WindowWithMock).task025.deferCreate = true; });
  await page.getByRole('button', { name: 'New terminal', exact: true }).click();
  await page.getByRole('dialog', { name: 'New terminal' }).getByRole('button', { name: 'Create terminal' }).click();
  await expect.poll(() => page.evaluate(() => (window as WindowWithMock).task025.pendingCreate)).toBe(true);
  // A poll that started after the launch began reports the session as running.
  await expect(page.locator('.session-row').filter({ hasText: 'Shell' })).toContainText('running');

  // Hold list responses after the reply so only the reply's own state can reach the sidebar.
  const rowAfterReply = await page.evaluate(async () => {
    const mock = (window as WindowWithMock).task025;
    mock.holdLists = true;
    mock.releaseCreate?.();
    // Wait until the launch reply reached the pane: the selected name only
    // becomes 'Shell' once showLaunched ran, independent of list polling.
    const deadline = performance.now() + 2000;
    while (performance.now() < deadline
      && document.querySelector('[aria-label="Terminal pane 1"] .selected-name')?.textContent !== 'Shell') {
      await new Promise(resolve => requestAnimationFrame(resolve));
    }
    return [...document.querySelectorAll('.session-row')]
      .filter(row => row.textContent?.includes('Shell')).map(row => row.textContent);
  });
  expect(rowAfterReply).toHaveLength(1);
  expect(rowAfterReply[0]).toContain('running');
  expect(rowAfterReply[0]).not.toContain('starting');
  await page.evaluate(() => {
    const mock = (window as WindowWithMock).task025;
    mock.holdLists = false;
    mock.openLists?.();
  });
  await expect(page.locator('.session-row').filter({ hasText: 'Shell' })).toContainText('running');
});

test('BL-097 keystrokes typed while a session is still starting reach the terminal', async ({ page }) => {
  // The CLI can prompt before the list poll reports Running; its answer must not be dropped.
  await installMock(page, { sessions: [session('alpha', 'Alpha', 'starting')], history: [] });
  await openTerminal(page);
  await page.getByRole('button', { name: /Alpha/ }).click();
  await page.getByRole('textbox', { name: 'Terminal input' }).focus();
  await page.keyboard.type('y');
  await expect.poll(() => callCount(page, 'terminal_input')).toBe(1);
});

test('BL-081 a Projects launch reply cannot regress a newer polled snapshot', async ({ page }) => {
  await installMock(page, {
    sessions: [session('alpha', 'Alpha')], history: [],
    projects: [{ id: '7', path: '/work/project', available: true }],
  });
  // Stay on Projects until the reply: navigating away unmounts Projects and its onLaunch is dropped.
  await page.getByRole('navigation', { name: 'Workspace' }).getByRole('button', { name: 'Projects', exact: true }).click();
  await page.evaluate(() => { (window as WindowWithMock).task025.deferCreate = true; });
  await page.getByRole('button', { name: 'Open terminal for /work/project' }).click();
  await expect.poll(() => page.evaluate(() => (window as WindowWithMock).task025.pendingCreate)).toBe(true);
  // A list poll that started after the launch began (so it is newer than the launch request)
  // reports the session as running. Wait until one has been served, then release the reply.
  await expect.poll(() => page.evaluate(() => {
    const mock = (window as WindowWithMock).task025;
    return mock.calls.filter(call => call.command === 'terminal_list').length > mock.listCallsAtLaunch;
  })).toBe(true);

  // Hold later list responses so only the reply's own state can reach the sidebar afterwards.
  await page.evaluate(() => {
    const mock = (window as WindowWithMock).task025;
    mock.holdLists = true;
    mock.releaseCreate?.();
  });
  // The reply succeeded and Projects navigated to the terminal view, which shows the pane's session.
  await expect(page.locator('[aria-label="Terminal pane 1"] .selected-name')).toHaveText('Project shell');
  const row = page.locator('.session-row').filter({ hasText: 'Project shell' });
  await expect(row).toContainText('running');
  await expect(row).not.toContainText('starting');
  await page.evaluate(() => {
    const mock = (window as WindowWithMock).task025;
    mock.holdLists = false;
    mock.openLists?.();
  });
  await expect(row).toContainText('running');
});

test('BL-026 search reports a match held in retained output beyond the xterm scrollback', async ({ page }) => {
  const filler = Array.from({ length: 4200 }, (_, index) => `filler line ${index}`).join('\r\n');
  await installMock(page, {
    sessions: [session('alpha', 'Alpha')], history: [], retainedOutput: `NEEDLE early\r\n${filler}\r\n`,
  });
  await openTerminal(page);
  await page.getByRole('button', { name: /Alpha/ }).click();
  const pane = page.getByRole('region', { name: 'Terminal pane 1' });
  await expect(pane.locator('.xterm-rows')).toContainText('filler line 4199');
  await expect(pane.locator('.xterm-rows')).not.toContainText('NEEDLE early');
  await pane.getByRole('button', { name: 'Search terminal output' }).click();
  const search = pane.getByRole('textbox', { name: 'Find in terminal' });
  await search.fill('needle early');
  await expect(pane.getByText('Match is outside the scrollback', { exact: true })).toBeVisible();
  await search.fill('absent phrase');
  await expect(pane.getByText('No match', { exact: true })).toBeVisible();
});

test('BL-080 retained search is debounced and reads only after typing pauses', async ({ page }) => {
  const filler = Array.from({ length: 4200 }, (_, index) => `filler line ${index}`).join('\r\n');
  await installMock(page, {
    sessions: [session('alpha', 'Alpha')], history: [], retainedOutput: `NEEDLE early\r\n${filler}\r\n`,
  });
  await openTerminal(page);
  await page.getByRole('button', { name: /Alpha/ }).click();
  const pane = page.getByRole('region', { name: 'Terminal pane 1' });
  await expect(pane.locator('.xterm-rows')).toContainText('filler line 4199');
  await pane.getByRole('button', { name: 'Search terminal output' }).click();
  const search = pane.getByRole('textbox', { name: 'Find in terminal' });
  const status = pane.getByRole('status');
  const readsBefore = await callCount(page, 'terminal_read');
  await search.pressSequentially('needle early', { delay: 30 });
  // Still inside the debounce window after the last keystroke: checking, not 'No match'.
  await expect(status).toHaveText('Searching…');
  await expect(pane.getByText('Match is outside the scrollback', { exact: true })).toBeVisible();
  // Each keystroke would have read without debounce (12 keys); the supersede check keeps reads to the last one.
  expect(await callCount(page, 'terminal_read') - readsBefore).toBeLessThanOrEqual(2);
});

test('BL-080 status never shows No match before the retained check finishes', async ({ page }) => {
  const filler = Array.from({ length: 4200 }, (_, index) => `filler line ${index}`).join('\r\n');
  await installMock(page, {
    sessions: [session('alpha', 'Alpha')], history: [], retainedOutput: `NEEDLE early\r\n${filler}\r\n`,
  });
  await openTerminal(page);
  await page.getByRole('button', { name: /Alpha/ }).click();
  const pane = page.getByRole('region', { name: 'Terminal pane 1' });
  await expect(pane.locator('.xterm-rows')).toContainText('filler line 4199');
  await pane.getByRole('button', { name: 'Search terminal output' }).click();
  const search = pane.getByRole('textbox', { name: 'Find in terminal' });
  const status = pane.getByRole('status');
  await page.evaluate(() => { (window as WindowWithMock).task025.deferRead = true; });
  await search.fill('needle early');
  // The retained read is held open, so the check is still running.
  await expect.poll(() => page.evaluate(() => typeof (window as WindowWithMock).task025.releaseRead === 'function')).toBe(true);
  await expect(status).toHaveText('Searching…');
  await page.evaluate(() => (window as WindowWithMock).task025.releaseRead?.());
  await expect(status).toHaveText('Match is outside the scrollback');
});

test('BL-080 ANSI escapes do not split a retained match', async ({ page }) => {
  const filler = Array.from({ length: 4200 }, (_, index) => `filler line ${index}`).join('\r\n');
  await installMock(page, {
    sessions: [session('alpha', 'Alpha')], history: [],
    retainedOutput: `spl\u001b[31mit-word\u001b[0m\r\n${filler}\r\n`,
  });
  await openTerminal(page);
  await page.getByRole('button', { name: /Alpha/ }).click();
  const pane = page.getByRole('region', { name: 'Terminal pane 1' });
  await expect(pane.locator('.xterm-rows')).toContainText('filler line 4199');
  await pane.getByRole('button', { name: 'Search terminal output' }).click();
  await pane.getByRole('textbox', { name: 'Find in terminal' }).fill('split-word');
  await expect(pane.getByText('Match is outside the scrollback', { exact: true })).toBeVisible();
});

test('BL-027 retry after a failed first History page repeats that page, not the stale last row', async ({ page }) => {
  const history = [session('h1', 'Done 1', 'exited', 3), session('h2', 'Done 2', 'exited', 2), session('h3', 'Done 3', 'exited', 1)];
  await installMock(page, { sessions: [], history });
  await openTerminal(page);
  const toggle = page.getByRole('button', { name: 'Terminal history' });
  const view = page.getByRole('region', { name: 'History' });
  await toggle.click();
  await expect(view.locator('.session-row')).toHaveCount(3);
  await toggle.click();

  const newer = session('h0', 'Done 0', 'exited', 4);
  await page.evaluate(record => {
    const mock = (window as WindowWithMock).task025;
    mock.history.unshift(record);
    mock.failHistory = true;
  }, newer);
  await toggle.click();
  await expect(view.getByRole('alert')).toHaveText('History unavailable');
  await view.getByRole('button', { name: 'Retry history' }).click();
  await expect(view.locator('.session-row')).toHaveCount(4);
  await expect(view.getByRole('button', { name: /Done 0/ })).toBeVisible();
  expect(await page.evaluate(() => (window as WindowWithMock).task025.calls
    .filter(call => call.command === 'terminal_history').at(-1)?.args.after ?? null)).toBeNull();
});

test('BL-028 the empty pane creates its terminal in that pane while another pane is focused', async ({ page }) => {
  await installMock(page, { sessions: [session('alpha', 'Alpha')], history: [] });
  await openTerminal(page);
  await page.getByRole('button', { name: /Alpha/ }).click();
  await page.getByRole('button', { name: 'Split terminal' }).click();
  const first = page.getByRole('region', { name: 'Terminal pane 1' });
  const second = page.getByRole('region', { name: 'Terminal pane 2' });
  await first.getByRole('button', { name: 'Select pane 1' }).click();
  // Activate without moving focus, so the globally focused pane still differs from the empty pane.
  await second.getByRole('button', { name: 'New terminal', exact: true }).dispatchEvent('click');
  await page.getByRole('dialog', { name: 'New terminal' }).getByRole('button', { name: 'Create terminal' }).click();
  await expect(second.locator('.selected-name')).toHaveText('Shell');
  await expect(first.locator('.selected-name')).toHaveText('Alpha');
});

test('BL-029 a permanently missing completed row stops reloading History on every poll', async ({ page }) => {
  await installMock(page, { sessions: [session('ghost', 'Ghost', 'exited')], history: [] });
  await openTerminal(page);
  await page.getByRole('button', { name: 'Terminal history' }).click();
  let last = -1;
  let stableSince = Date.now();
  await expect.poll(async () => {
    const count = await callCount(page, 'terminal_history');
    if (count !== last) {
      last = count;
      stableSince = Date.now();
    }
    return Date.now() - stableSince > 2500;
  }, { timeout: 20_000, intervals: [500] }).toBe(true);
  // One open plus a bounded number of retries for the same missing session.
  expect(last).toBeLessThanOrEqual(6);
});

test('BL-046 Load more is blocked while the first Focus page refreshes', async ({ page }) => {
  const records = Array.from({ length: 51 }, (_, index) => ({
    id: `f${50 - index}`, projectPath: null, startedUtcMs: 1_710_045_000_000 + index, status: 'completed', elapsedMs: 60_000,
  }));
  await installMock(page, { sessions: [], history: [], focusHistory: records });
  await page.getByRole('navigation', { name: 'Workspace' }).getByRole('button', { name: 'Focus' }).click();
  const loadMore = page.getByRole('button', { name: 'Load more focus history' });
  await expect(loadMore).toBeVisible();
  await page.evaluate(() => { (window as WindowWithMock).task025.deferFocusHistory = true; });
  await page.getByRole('button', { name: 'Start focus' }).click();
  await expect(page.getByRole('button', { name: 'Pause' })).toBeVisible();
  // The first-page refresh is pending, so Load more must not run with the old cursor.
  await expect(loadMore).toBeDisabled();
  expect(await page.evaluate(() => (window as WindowWithMock).task025.calls
    .filter(call => call.command === 'focus_history' && call.args.before).length)).toBe(0);
  await page.evaluate(() => (window as WindowWithMock).task025.releaseFocusHistory?.());
  await expect(loadMore).toBeEnabled();
});
