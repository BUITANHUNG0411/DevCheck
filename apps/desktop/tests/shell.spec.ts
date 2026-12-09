import { expect, test as base } from '@playwright/test';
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

test('keyboard navigation exposes the current page and moves visible focus to its heading', async ({ page }) => {
  await page.goto(appUrl);
  const navigation = page.getByRole('navigation', { name: 'Workspace' });
  const skip = page.getByRole('link', { name: 'Skip to content' });
  await page.keyboard.press('Tab');
  await expect(skip).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(page.getByRole('heading', { name: 'Overview', exact: true })).toBeFocused();

  await navigation.getByRole('button', { name: 'Overview' }).focus();
  await page.keyboard.press('Tab');
  const terminal = navigation.getByRole('button', { name: 'Terminal', exact: true });
  await expect(terminal).toBeFocused();
  await expect(terminal).toHaveCSS('outline-style', 'solid');
  await page.keyboard.press('Enter');
  await expect(terminal).toHaveAttribute('aria-current', 'page');
  await expect(navigation.locator('[aria-current="page"]')).toHaveCount(1);
  await expect(page.getByRole('heading', { level: 1, name: 'Terminal' })).toBeFocused();

  for (const name of ['Projects', 'Focus', 'Agents', 'Settings', 'Overview']) {
    await navigation.getByRole('button', { name, exact: true }).click();
    await expect(page.getByRole('heading', { level: 1, name })).toBeFocused();
    await expect(navigation.getByRole('button', { name, exact: true })).toHaveAttribute('aria-current', 'page');
  }
});

test('appearance follows the system, persists overrides, and honors reduced motion', async ({ page }) => {
  await page.emulateMedia({ colorScheme: 'dark', reducedMotion: 'reduce' });
  await page.goto(appUrl);
  const root = page.locator('html');
  const navigation = page.getByRole('navigation', { name: 'Workspace' });
  await navigation.getByRole('button', { name: 'Settings' }).click();
  await expect(root).toHaveCSS('color-scheme', 'dark');
  await expect(page.getByRole('radio', { name: 'System' })).toBeChecked();
  await expect(page.getByText('Reduced motion is on.')).toBeVisible();
  await page.emulateMedia({ colorScheme: 'light', reducedMotion: 'reduce' });
  await expect(root).toHaveCSS('color-scheme', 'light');
  await expect(root).toHaveCSS('background-color', 'rgb(245, 247, 249)');
  await page.getByRole('radio', { name: 'Dark' }).check();
  await expect(root).toHaveCSS('color-scheme', 'dark');
  await expect(root).toHaveCSS('background-color', 'rgb(16, 20, 28)');
  await page.reload();
  await expect(root).toHaveCSS('color-scheme', 'dark');
  await navigation.getByRole('button', { name: 'Settings' }).click();
  await expect(page.getByRole('radio', { name: 'Dark' })).toBeChecked();
  await page.getByRole('radio', { name: 'Light' }).check();
  await page.emulateMedia({ colorScheme: 'dark', reducedMotion: 'no-preference' });
  await expect(root).toHaveCSS('color-scheme', 'light');
  await expect(page.getByText('Reduced motion is off.')).toBeVisible();
  await page.getByRole('radio', { name: 'System' }).check();
  await expect(root).toHaveCSS('color-scheme', 'dark');
});

test('dashboard remains usable in a narrow window and identifies unavailable features', async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 860 });
  await page.goto(appUrl);
  const first = page.getByRole('region', { name: 'Active terminals' });
  const second = page.getByRole('region', { name: 'Recent projects' });
  expect((await first.boundingBox())!.y).toBe((await second.boundingBox())!.y);
  await page.setViewportSize({ width: 360, height: 740 });
  expect((await first.boundingBox())!.y).toBeLessThan((await second.boundingBox())!.y);
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBe(360);
  for (const name of ['Active terminals', 'Recent projects', 'Focus state', 'Now playing']) {
    await expect(page.getByRole('region', { name }).getByText('Unavailable', { exact: true })).toBeVisible();
  }
  await expect(page.getByRole('button', { name: 'New terminal', exact: true })).toBeDisabled();
});

test('terminal status progresses from loading to empty, error, and recovery', async ({ page }) => {
  const session: Session = {
    id: 'shell-1',
    name: 'Local shell',
    state: 'running',
    launch: { executable: '/bin/bash', args: [], cwd: '/workspace', kind: 'shell', projectId: null, agentId: null },
    pid: 123,
    processGroup: 123,
    createdAt: 0,
    lastActivity: 0,
    exitCode: null,
    exitSignal: null,
    error: null,
  };
  await page.addInitScript(mockSession => {
    // Stand in for Tauri commands without launching a process.
    let state = 'loading';
    let release: () => void;
    const firstList = new Promise<void>(resolve => { release = resolve; });
    window.addEventListener('devdeck-test-list', event => {
      state = (event as CustomEvent<string>).detail;
      release();
    });
    Object.assign(window, {
      isTauri: true,
      __TAURI_INTERNALS__: {
        invoke: async (command: string, args: unknown) => {
          if (command === 'terminal_resize') return;
          if (command === 'media_now_playing') return { kind: 'ready', track: null };
          if (command === 'terminal_read') {
            // Frame: u64 LE offset, finished flag, then bytes. Output is served once at offset 0.
            const requested = (args as { offset: number }).offset;
            const bytes = requested === 0 ? new TextEncoder().encode('devdeck output\r\n') : new Uint8Array();
            const frame = new Uint8Array(9 + bytes.length);
            new DataView(frame.buffer).setBigUint64(0, BigInt(requested), true);
            frame[8] = 1;
            frame.set(bytes, 9);
            return frame.buffer;
          }
          if (command !== 'terminal_list') throw new Error('Unexpected command: ' + command);
          await firstList;
          if (state === 'error') throw new Error('Could not read sessions');
          if (state === 'live') return [mockSession];
          return [];
        },
      },
    });
  }, session);
  await page.emulateMedia({ reducedMotion: 'no-preference' });
  await page.goto(appUrl);
  const card = page.getByRole('region', { name: 'Active terminals' });
  const terminal = page.getByRole('region', { name: 'Integrated terminal' });
  const setList = (state: string) => page.evaluate(value =>
    window.dispatchEvent(new CustomEvent('devdeck-test-list', { detail: value })), state);
  await expect(card.getByRole('status')).toHaveText(/Loading/);
  await setList('empty');
  await expect(card.getByRole('status')).toHaveText(/No active terminals/);
  const newTerminal = page.getByRole('button', { name: 'New terminal', exact: true }).first();
  await newTerminal.focus();
  await page.keyboard.press('Enter');
  const dialog = page.getByRole('dialog', { name: 'New terminal' });
  await expect(dialog.getByRole('textbox', { name: 'Session name' })).toBeFocused();
  await page.keyboard.press('Escape');
  await expect(dialog).toBeHidden();
  await expect(newTerminal).toBeFocused();
  const workbenchNewTerminal = terminal.getByRole('button', { name: 'New terminal' });
  await page.keyboard.press('Tab');
  await expect(workbenchNewTerminal).toBeFocused();
  await setList('error');
  await expect(card.getByRole('status')).toHaveText(/Error.*Could not read sessions/);
  await expect(terminal.getByRole('heading', { name: 'Terminal list unavailable' })).toBeVisible();
  await expect(terminal.getByRole('alert')).toHaveText(/Could not read sessions/);
  await expect(workbenchNewTerminal).toBeFocused();
  await setList('live');
  await expect(card.getByRole('status')).toHaveText(/1 active terminal/);
  const row = page.getByRole('button', { name: /Local shell/ });
  await row.click();
  const input = page.locator('.xterm-helper-textarea');
  await input.focus();
  await expect(input).toBeFocused();
  const cursor = terminal.locator('.xterm-cursor');
  await expect(cursor).not.toHaveCSS('animation-name', 'none');
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await expect(cursor).toHaveCSS('animation-name', 'none');
  await expect(input).toBeFocused();
  await page.keyboard.press('Control+F6');
  await expect(page.getByRole('button', { name: 'Search terminal output' })).toBeFocused();

  const navigation = page.getByRole('navigation', { name: 'Workspace' });
  await navigation.getByRole('button', { name: 'Settings' }).click();
  await expect(terminal).toBeHidden();
  await expect(input).toBeAttached();
  await navigation.getByRole('button', { name: 'Terminal', exact: true }).click();
  await expect(terminal).toBeVisible();
  await expect(row).toHaveAttribute('aria-pressed', 'true');
  await expect(terminal.locator('.xterm-rows')).toContainText('devdeck output');
});

test('terminal input remains ordered and complete while output replay is pending', async ({ page }) => {
  const session: Session = {
    id: 'replay-shell',
    name: 'Replay shell',
    state: 'running',
    launch: { executable: '/bin/bash', args: [], cwd: '/workspace', kind: 'shell', projectId: null, agentId: null },
    pid: 123,
    processGroup: 123,
    createdAt: 0,
    lastActivity: 0,
    exitCode: null,
    exitSignal: null,
    error: null,
  };
  await page.addInitScript(mockSession => {
    let releaseReplay: () => void;
    const replay = new Promise<void>(resolve => { releaseReplay = resolve; });
    const input: number[] = [];
    Object.assign(window, {
      isTauri: true,
      __devdeckInput: input,
      __devdeckReplayRequested: false,
      __releaseReplay: () => releaseReplay(),
      __TAURI_INTERNALS__: {
        invoke: async (command: string, args: unknown) => {
          if (command === 'terminal_list') return [mockSession];
          if (command === 'terminal_resize' || command === 'terminal_input') {
            if (command === 'terminal_input') input.push(...(args as { bytes: number[] }).bytes);
            return;
          }
          if (command === 'terminal_read') {
            (window as typeof window & { __devdeckReplayRequested: boolean }).__devdeckReplayRequested = true;
            window.dispatchEvent(new Event('devdeck-replay-requested'));
            await replay;
            const bytes = new TextEncoder().encode('replayed output\r\n');
            const frame = new Uint8Array(9 + bytes.length);
            new DataView(frame.buffer).setBigUint64(0, 0n, true);
            frame[8] = 1;
            frame.set(bytes, 9);
            return frame.buffer;
          }
          throw new Error('Unexpected command: ' + command);
        },
      },
    });
  }, session);
  await page.goto(appUrl);
  const terminal = page.getByRole('region', { name: 'Integrated terminal' });
  await page.getByRole('button', { name: /Replay shell/ }).click();
  const input = page.locator('.xterm-helper-textarea');
  await input.focus();
  await expect(input).toBeFocused();
  await page.waitForFunction(() => (window as typeof window & { __devdeckReplayRequested: boolean }).__devdeckReplayRequested);

  // Keep the first replay read unresolved so input is exercised during asynchronous replay.
  const payload = 'terminal-input-during-replay/'.repeat(600);
  await page.keyboard.insertText(payload);
  await expect.poll(() => page.evaluate(() => (window as typeof window & { __devdeckInput: number[] }).__devdeckInput.length))
    .toBe(new TextEncoder().encode(payload).length);
  const delivered = await page.evaluate(() => new TextDecoder().decode(
    new Uint8Array((window as typeof window & { __devdeckInput: number[] }).__devdeckInput),
  ));
  expect(delivered).toBe(payload);

  await page.evaluate(() => (window as typeof window & { __releaseReplay: () => void }).__releaseReplay());
  await expect(terminal.locator('.xterm-rows')).toContainText('replayed output');
});

const workspaceSessions: Session[] = ['Alpha', 'Beta', 'Gamma'].map(name => ({
  id: name.toLowerCase(),
  name,
  state: 'running',
  launch: { executable: '/bin/sh', args: [], cwd: '/workspace', kind: 'shell', projectId: null, agentId: null },
  pid: null, processGroup: null, createdAt: 0, lastActivity: 0, exitCode: null, exitSignal: null, error: null,
}));

type WorkspaceCall = { command: string; args: { id?: string; name?: string; cols?: number; rows?: number; bytes?: number[]; after?: Session | null } };
interface WorkspaceMock {
  calls: WorkspaceCall[];
  clipboard: string;
  settleRename: (error?: string) => void;
  deferList: boolean;
  releaseList?: () => void;
  releasePostCreateList?: () => void;
  deferInput: boolean;
  releaseInput?: () => void;
  finish: (id: string) => void;
  commitExit: (id: string) => void;
}
type WorkspaceWindow = typeof window & { workspaceMock: WorkspaceMock };

async function mockWorkspace(page: import('@playwright/test').Page, history: Session[] = [], fillGrid = false) {
  await page.addInitScript(({ sessions, history, fillGrid }) => {
    const mock: WorkspaceMock = {
      calls: [], clipboard: '', settleRename: () => {}, deferList: false, deferInput: false,
      finish: id => { sessions.find(session => session.id === id)!.state = 'exited'; },
      commitExit: id => { history.unshift(sessions.find(session => session.id === id)!); },
    };
    Object.defineProperty(navigator, 'clipboard', {
      value: {
        writeText: async (text: string) => { mock.clipboard = text; },
        readText: async () => mock.clipboard,
      },
    });
    Object.assign(window, {
      isTauri: true,
      workspaceMock: mock,
      __TAURI_INTERNALS__: {
        invoke: async (command: string, args: WorkspaceCall['args']) => {
          mock.calls.push({ command, args });
          if (command === 'terminal_list') {
            const list = structuredClone([...sessions, ...history.filter(item =>
              !sessions.some(session => session.id === item.id))]);
            if (mock.deferList) {
              mock.deferList = false;
              await new Promise<void>(resolve => { mock.releaseList = resolve; });
            } else if (mock.releaseList && list.some(session => session.id === 'new')) {
              await new Promise<void>(resolve => { mock.releasePostCreateList = resolve; });
            }
            return list;
          }
          if (command === 'terminal_history') {
            const start = args.after ? history.findIndex(session => session.id === args.after?.id) + 1 : 0;
            return history.slice(start, start + 50);
          }
          if (command === 'terminal_stop') {
            const session = [...sessions, ...history].find(item => item.id === args.id);
            if (session?.scopeCleanupPending) {
              session.scopeCleanupPending = false;
              return;
            }
            throw new Error('No pending cleanup');
          }
          if (command === 'terminal_rename') {
            await new Promise<void>((resolve, reject) => {
              mock.settleRename = error => error ? reject(new Error(error)) : resolve();
            });
            const session = sessions.find(session => session.id === args.id);
            if (session) session.name = args.name ?? '';
            return;
          }
          if (command === 'terminal_create') {
            const session = { ...sessions[0], id: 'new', name: args.name ?? '' };
            sessions.push(session);
            return session;
          }
          if (command === 'terminal_resize') return;
          if (command === 'terminal_input') {
            if (mock.deferInput) {
              mock.deferInput = false;
              await new Promise<void>(resolve => { mock.releaseInput = resolve; });
            }
            return;
          }
          if (command === 'terminal_read') {
            const output = fillGrid ? 'X'.repeat(4000) + '\r\n'
              : `Output for ${args.id}\r\nneedle first\r\n\r\nNEEDLE second\r\n\x1b[?2004h`;
            const bytes = new TextEncoder().encode(output);
            const frame = new Uint8Array(9 + bytes.length);
            frame[8] = 1;
            frame.set(bytes, 9);
            return frame.buffer;
          }
          if (command === 'media_now_playing') return { kind: 'ready', track: null };
          throw new Error('Unexpected command: ' + command);
        },
      },
    });
  }, { sessions: workspaceSessions, history, fillGrid });

  await page.goto(appUrl);
  const terminal = page.getByRole('navigation', { name: 'Workspace' }).getByRole('button', { name: 'Terminal', exact: true });
  await terminal.focus();
  await page.keyboard.press('Enter');
}

test('TASK-012 A1 fits and sends both visible grids on window and split resize', async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await mockWorkspace(page, [], true);
  await page.getByRole('button', { name: /Alpha/ }).click();
  await page.getByRole('button', { name: 'Split terminal' }).click();
  await page.getByRole('button', { name: /Beta/ }).click();

  async function dimensions() {
    return page.evaluate(() => ['alpha', 'beta'].map((id, pane) => {
      const region = document.querySelector(`[aria-label="Terminal pane ${pane + 1}"]`)!;
      const screen = region.querySelector('.xterm-screen')!.getBoundingClientRect();
      const host = region.querySelector('.terminal-screen')!;
      const style = getComputedStyle(host);
      const width = host.clientWidth - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight);
      const { calls } = (window as WorkspaceWindow).workspaceMock;
      const size = calls.filter(call => call.command === 'terminal_resize' && call.args.id === id).at(-1)?.args;
      const renderedRows = [...region.querySelectorAll('.xterm-rows > div')];
      // The fixture prints a run of single-column glyphs that wraps at the visible edge.
      const renderedCols = Math.max(0, ...renderedRows.map(row => row.textContent?.match(/^X+$/)?.[0].length ?? 0));
      return {
        cols: size?.cols ?? 0,
        rows: size?.rows ?? 0,
        renderedRows: renderedRows.length,
        renderedCols,
        width: screen.width,
        available: width,
      };
    }));
  }

  type Grid = Awaited<ReturnType<typeof dimensions>>[number];
  const fits = ({ cols, rows, renderedCols, renderedRows, width, available }: Grid) =>
    cols > 0 && rows > 0 && cols === renderedCols && rows === renderedRows
    && width <= available + 1 && available - width < width / renderedCols + 18;
  await expect.poll(async () => (await dimensions()).every(fits)).toBe(true);
  const original = await dimensions();
  const split = page.getByRole('slider', { name: 'Terminal split position' });
  await split.focus();
  await page.keyboard.press('End');
  await expect.poll(async () => {
    const [left, right] = await dimensions();
    return fits(left) && fits(right) && left.cols > original[0].cols && right.cols < original[1].cols
      && Math.abs(left.width / left.cols - right.width / right.cols) < 0.1;
  }).toBe(true);
  const resized = await dimensions();
  await page.setViewportSize({ width: 1440, height: 1000 });
  await expect.poll(async () => (await dimensions()).every((grid, i) =>
    fits(grid) && grid.cols > resized[i].cols && grid.rows > resized[i].rows)).toBe(true);
});

test('TASK-012 A2 A3 A7 selects one pane per session and reopens retained output by keyboard', async ({ page }) => {
  await mockWorkspace(page);
  const row = (name: string) => page.getByRole('button', { name: new RegExp(name) });
  async function activate(button: ReturnType<typeof row>) {
    await button.focus();
    await page.keyboard.press('Enter');
  }
  await activate(row('Alpha'));
  await activate(page.getByRole('button', { name: 'Split terminal' }));
  await activate(row('Beta'));
  const first = page.getByRole('region', { name: 'Terminal pane 1' });
  const second = page.getByRole('region', { name: 'Terminal pane 2' });
  await expect(first.locator('.xterm-rows')).toContainText('Output for alpha');
  await expect(second.locator('.xterm-rows')).toContainText('Output for beta');
  await activate(row('Alpha'));
  await expect(first.locator('.xterm-rows')).toContainText('Output for alpha');
  await expect(second.locator('.xterm-rows')).toContainText('Output for beta');
  await expect(row('Alpha')).toHaveAttribute('aria-pressed', 'true');
  await activate(first.getByRole('button', { name: 'Close pane' }));
  await expect(first).toBeHidden();
  await expect(second.getByRole('button', { name: 'Select pane 2' })).toBeFocused();
  await expect(row('Alpha')).toBeVisible();
  await expect(second.locator('.xterm-rows')).toContainText('Output for beta');
  await activate(page.getByRole('button', { name: 'Split terminal' }));
  await activate(row('Alpha'));
  await expect(first.locator('.xterm-rows')).toContainText('Output for alpha');
  await expect(second.locator('.xterm-rows')).toContainText('Output for beta');
  expect(await page.evaluate(() => (window as WorkspaceWindow).workspaceMock.calls
    .filter(call => call.command === 'terminal_stop'))).toEqual([]);

  await activate(second.getByRole('button', { name: 'Select pane 2' }));
  await activate(row('Gamma'));
  await expect(first.locator('.xterm-rows')).toContainText('Output for alpha');
  await expect(second.locator('.xterm-rows')).toContainText('Output for gamma');
  const nav = page.getByRole('navigation', { name: 'Workspace' });
  await activate(nav.getByRole('button', { name: 'Overview', exact: true }));
  await expect(page.locator('.xterm-rows:visible')).toHaveCount(1);
  await expect(page.locator('.xterm-rows:visible')).toContainText('Output for gamma');
  await activate(nav.getByRole('button', { name: 'Terminal', exact: true }));
  await expect(first.locator('.xterm-rows')).toContainText('Output for alpha');
  await expect(second.locator('.xterm-rows')).toContainText('Output for gamma');
});

test('TASK-012 A2 a pre-create list response cannot replace the selected session', async ({ page }) => {
  await mockWorkspace(page);
  await page.getByRole('button', { name: /Alpha/ }).click();
  await page.evaluate(() => { (window as WorkspaceWindow).workspaceMock.deferList = true; });
  await page.waitForFunction(() => !!(window as WorkspaceWindow).workspaceMock.releaseList);
  await page.getByRole('button', { name: 'New terminal', exact: true }).click();
  const dialog = page.getByRole('dialog', { name: 'New terminal' });
  await dialog.getByRole('textbox', { name: 'Session name' }).fill('Fresh shell');
  await dialog.getByRole('button', { name: 'Create terminal' }).click();
  const pane = page.getByRole('region', { name: 'Terminal pane 1' });
  await expect(pane.locator('.xterm-rows')).toContainText('Output for new');
  await page.evaluate(async () => {
    const mock = (window as WorkspaceWindow).workspaceMock;
    mock.releaseList?.();
    await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
  });
  await expect(page.getByRole('button', { name: /Fresh shell/ })).toHaveAttribute('aria-pressed', 'true');
  await expect(pane.locator('.xterm-rows')).toContainText('Output for new');
  await page.evaluate(() => {
    const mock = (window as WorkspaceWindow).workspaceMock;
    mock.releaseList = undefined;
    mock.releasePostCreateList?.();
  });
});

test('TASK-012 A7 reaches the second xterm from the first with keyboard navigation', async ({ page }) => {
  await mockWorkspace(page);
  await page.getByRole('button', { name: /Alpha/ }).click();
  await page.getByRole('button', { name: 'Split terminal' }).click();
  await page.getByRole('button', { name: /Beta/ }).click();
  const first = page.getByRole('region', { name: 'Terminal pane 1' });
  const second = page.getByRole('region', { name: 'Terminal pane 2' });
  const input = (pane: typeof first) => pane.getByRole('textbox', { name: 'Terminal input' });

  await page.getByRole('slider', { name: 'Terminal split position' }).focus();
  await page.keyboard.press('Tab');
  await expect(first.getByRole('button', { name: 'Select pane 1' })).toBeFocused();
  for (let i = 0; i < 8; i++) await page.keyboard.press('Tab');
  await expect(input(first)).toBeFocused();
  await page.keyboard.press('Control+Shift+F6');
  await expect(second.getByRole('button', { name: 'Select pane 2' })).toBeFocused();
  for (let i = 0; i < 8; i++) await page.keyboard.press('Tab');
  await expect(input(second)).toBeFocused();
  await page.keyboard.press('x');
  await expect.poll(() => page.evaluate(() => (window as WorkspaceWindow).workspaceMock.calls
    .filter(call => call.command === 'terminal_input').map(call => call.args)))
    .toEqual([{ id: 'beta', bytes: [120] }]);
});

test('TASK-012 A4 A5 searches retained output and copies and pastes through bounded input', async ({ page }) => {
  await mockWorkspace(page);
  await page.getByRole('button', { name: /Alpha/ }).click();
  const pane = page.getByRole('region', { name: 'Terminal pane 1' });
  await expect(pane.locator('.xterm-rows')).toContainText('NEEDLE second');
  await pane.getByRole('textbox', { name: 'Terminal input' }).focus();
  await page.keyboard.press('Control+F6');
  await expect(pane.getByRole('button', { name: 'Search terminal output' })).toBeFocused();
  await page.keyboard.press('Enter');

  const search = pane.getByRole('textbox', { name: 'Find in terminal' });
  await expect(search).toBeFocused();
  await search.fill('needle');
  const clipboard = () => page.evaluate(() => (window as WorkspaceWindow).workspaceMock.clipboard);
  const copy = pane.getByRole('button', { name: 'Copy terminal selection' });
  await copy.click();
  await expect.poll(clipboard).toMatch(/^(needle|NEEDLE)$/);
  const firstMatch = await clipboard();
  const nextMatch = firstMatch === 'needle' ? 'NEEDLE' : 'needle';
  await search.focus();
  await page.keyboard.press('Enter');
  await copy.click();
  await expect.poll(clipboard).toBe(nextMatch);
  await pane.getByRole('button', { name: 'Previous match' }).click();
  await copy.click();
  await expect.poll(clipboard).toBe(firstMatch);
  await search.fill('missing phrase');
  await expect(pane.getByText('No match', { exact: true })).toBeVisible();

  const payload = 'é🦊text'.repeat(9000);
  await page.evaluate(text => { (window as WorkspaceWindow).workspaceMock.clipboard = text; }, payload);
  await pane.getByRole('button', { name: 'Paste into terminal' }).click();
  const bracketed = `\x1b[200~${payload}\x1b[201~`;
  const bytes = new TextEncoder().encode(bracketed);
  const input = () => page.evaluate(() => (window as WorkspaceWindow).workspaceMock.calls
    .filter(call => call.command === 'terminal_input').map(call => call.args));
  await expect.poll(async () => (await input()).reduce((sum, call) => sum + (call.bytes?.length ?? 0), 0)).toBe(bytes.length);
  const frames = await input();
  expect(frames.length).toBeGreaterThan(1);
  expect(frames.every(call => call.id === 'alpha' && call.bytes!.length <= 64 * 1024)).toBe(true);
  expect(new TextDecoder().decode(Uint8Array.from(frames.flatMap(call => call.bytes!)))).toBe(bracketed);
});

test('TASK-012 A5 completes a bracketed paste to its original session after the pane closes', async ({ page }) => {
  await mockWorkspace(page);
  await page.getByRole('button', { name: /Alpha/ }).click();
  const first = page.getByRole('region', { name: 'Terminal pane 1' });
  await expect(first.locator('.xterm-rows')).toContainText('NEEDLE second');
  const payload = 'é🦊text'.repeat(9000);
  await page.evaluate(text => {
    const mock = (window as WorkspaceWindow).workspaceMock;
    mock.clipboard = text;
    mock.deferInput = true;
  }, payload);
  await first.getByRole('button', { name: 'Paste into terminal' }).click();
  await page.waitForFunction(() => !!(window as WorkspaceWindow).workspaceMock.releaseInput);

  const input = () => page.evaluate(() => (window as WorkspaceWindow).workspaceMock.calls
    .filter(call => call.command === 'terminal_input').map(call => call.args));
  expect(await input()).toHaveLength(1);
  await first.getByRole('button', { name: 'Close pane' }).click();
  await expect(first.getByRole('textbox', { name: 'Terminal input' })).toHaveCount(0);
  await page.getByRole('button', { name: /Beta/ }).click();
  await expect(first.locator('.xterm-rows')).toContainText('Output for beta');
  await page.evaluate(() => (window as WorkspaceWindow).workspaceMock.releaseInput?.());

  const bracketed = `\x1b[200~${payload}\x1b[201~`;
  await expect.poll(async () => new TextDecoder().decode(Uint8Array.from(
    (await input()).flatMap(call => call.bytes!),
  ))).toBe(bracketed);
  expect((await input()).every(call => call.id === 'alpha' && call.bytes!.length <= 64 * 1024)).toBe(true);
});

test('TASK-012 A8 keeps the rename dialog open through a failed commit and permits retry', async ({ page }) => {
  await mockWorkspace(page);
  await page.getByRole('button', { name: /Alpha/ }).click();
  await page.getByRole('button', { name: 'Rename terminal' }).focus();
  await page.keyboard.press('Enter');
  const dialog = page.getByRole('dialog', { name: 'Rename terminal' });
  const name = dialog.getByRole('textbox', { name: 'Session name' });
  await expect(name).toBeFocused();
  await name.fill('Renamed shell');
  const save = dialog.getByRole('button', { name: 'Save name' });
  await page.keyboard.press('Enter');
  await expect(save).toBeDisabled();
  await page.keyboard.press('Escape');
  await expect(dialog).toBeVisible();
  await page.evaluate(() => (window as WorkspaceWindow).workspaceMock.settleRename('Could not commit rename'));
  await expect(dialog.getByRole('alert')).toHaveText('Could not commit rename');
  await expect(name).toHaveValue('Renamed shell');
  await expect(page.locator('.session-row').filter({ hasText: 'Alpha' })).toHaveText(/Alpha.*running/);
  await save.click();
  await page.evaluate(() => (window as WorkspaceWindow).workspaceMock.settleRename());
  await expect(dialog).toBeHidden();
  await expect(page.getByRole('button', { name: /Renamed shell/ })).toHaveAttribute('aria-pressed', 'true');
});

test('TASK-012 A9 loads completed history through the 50-record IPC cursor', async ({ page }) => {
  const history: Session[] = Array.from({ length: 51 }, (_, index) => ({
    ...workspaceSessions[0], id: `history-${index}`, name: `Completed ${index + 1}`, state: 'exited',
    createdAt: 51 - index,
  }));
  await mockWorkspace(page, history);
  await page.getByRole('button', { name: 'Terminal history' }).focus();
  await page.keyboard.press('Enter');
  const view = page.getByRole('region', { name: 'History' });
  await expect(view.locator('.session-row')).toHaveCount(50);
  await expect(view.getByRole('button', { name: /Completed 51/ })).toHaveCount(0);
  await view.getByRole('button', { name: 'Load more history' }).focus();
  await page.keyboard.press('Enter');
  await expect(view.locator('.session-row')).toHaveCount(51);
  await expect(view.getByRole('button', { name: 'Load more history' })).toBeHidden();
  expect(await page.evaluate(() => (window as WorkspaceWindow).workspaceMock.calls
    .filter(call => call.command === 'terminal_history').map(call => call.args.after?.id ?? null)))
    .toEqual([null, 'history-49']);
  await view.getByRole('button', { name: /Completed 51/ }).click();
  await expect(page.getByRole('button', { name: 'Restart terminal' })).toBeVisible();
});

test('TASK-012 History refreshes an open page when a running session exits and commits', async ({ page }) => {
  await mockWorkspace(page);
  const active = page.getByRole('region', { name: 'Active sessions' });
  const history = page.getByRole('region', { name: 'History' });
  await expect(active.getByRole('button', { name: /Alpha/ })).toBeVisible();
  await page.getByRole('button', { name: 'Terminal history' }).click();
  await expect(history.getByText('No completed sessions')).toBeVisible();
  await page.evaluate(() => (window as WorkspaceWindow).workspaceMock.finish('alpha'));
  await expect(active.getByRole('button', { name: /Alpha/ })).toHaveCount(0);
  // The list can observe exit before SQLite commits it. Wait for that refresh
  // to read an empty History page before making the durable record available.
  await expect.poll(() => page.evaluate(() => (window as WorkspaceWindow).workspaceMock.calls
    .filter(call => call.command === 'terminal_history').length)).toBeGreaterThan(1);
  await expect(history.getByText('No completed sessions')).toBeVisible();
  await page.evaluate(() => (window as WorkspaceWindow).workspaceMock.commitExit('alpha'));
  await expect(history.getByRole('button', { name: /Alpha.*exited/ })).toBeVisible();
});

test('TASK-013 projects show loading, empty, errors and stale paths and confirm discovery', async ({ page }) => {
  await page.addInitScript(() => {
    let state = 'empty';
    let release!: () => void;
    const firstList = new Promise<void>(resolve => { release = resolve; });
    const project = { id: '1', path: '/work/example', available: true };
    window.addEventListener('devdeck-test-projects', event => {
      state = (event as CustomEvent<string>).detail;
      release();
    });
    Object.assign(window, {
      isTauri: true,
      __TAURI_INTERNALS__: {
        invoke: async (command: string, args: { root?: string; path?: string; id?: string }) => {
          switch (command) {
            case 'terminal_list': return [];
            case 'media_now_playing': return { kind: 'ready', track: null };
            case 'project_list':
              await firstList;
              if (state === 'error') throw new Error('Could not read projects');
              return state === 'empty' ? [] : [{ ...project, available: state === 'ready' }];
            case 'project_discover':
              if (args.root !== '/work') throw new Error('Incorrect root');
              return { paths: [project.path], truncated: false };
            case 'project_register':
              if (args.path !== project.path) throw new Error('Incorrect path');
              state = 'ready';
              return project;
            case 'project_git_status':
              if (args.id !== project.id) throw new Error('Incorrect ID');
              return { kind: 'ready', status: {
                head: { kind: 'branch', branch: 'main' },
                upstream: { branch: 'origin/main', ahead: 2, behind: 1 },
                changes: [{ kind: 'untracked', code: '??', path: [45, 120, 10, 255], originalPath: null }],
              } };
            case 'project_launch':
              if (args.id !== project.id) throw new Error('Incorrect ID');
              state = 'stale';
              throw new Error('Project directory is unavailable');
            default: throw new Error('Unexpected command: ' + command);
          }
        },
      },
    });
  });
  await page.goto(appUrl);
  await page.getByRole('navigation', { name: 'Workspace' }).getByRole('button', { name: 'Projects' }).click();
  const list = page.getByRole('region', { name: 'Registered projects' });
  const refresh = list.getByRole('button', { name: 'Refresh projects' });
  const update = (state: string) => page.evaluate(value =>
    window.dispatchEvent(new CustomEvent('devdeck-test-projects', { detail: value })), state);
  await expect(list.getByRole('status')).toHaveText('Loading projects…');
  await update('error');
  await expect(list.getByRole('alert')).toHaveText('Could not read projects');
  await update('empty');
  await refresh.click();
  await expect(list.getByText('No registered projects.')).toBeVisible();

  await page.getByRole('textbox', { name: 'Discovery root' }).fill('/work');
  await page.getByRole('button', { name: 'Find directories' }).click();
  const confirm = page.getByRole('button', { name: 'Register /work/example' });
  await expect(confirm).toBeVisible();
  await expect(list.getByText('No registered projects.')).toBeVisible();
  await confirm.click();
  await list.getByRole('button', { name: 'Git status for /work/example' }).click();
  const git = list.getByRole('region', { name: 'Git status for /work/example' });
  await expect(git.getByRole('status')).toHaveText('main · 1 changed path');
  await expect(git.getByText('Upstream origin/main · Ahead 2, behind 1')).toBeVisible();
  await expect(git.getByRole('list', { name: 'Changed files' })).toContainText('Untracked "-x\\x0a\\xff"');
  const launch = list.getByRole('button', { name: 'Open terminal for /work/example' });
  await launch.click();
  await expect(list.getByRole('alert')).toHaveText('Project directory is unavailable');
  await expect(list.getByText('Directory unavailable', { exact: true })).toBeVisible();
  await expect(launch).toHaveCount(0);
});

test('TASK-015 keeps cleanup available for a finished run until the retry succeeds', async ({ page }) => {
  const run: Session = {
    ...workspaceSessions[0],
    id: 'cancelled-run',
    name: 'Cancelled build',
    launch: { ...workspaceSessions[0].launch, kind: 'run' },
    state: 'terminated',
    scopeCleanupPending: true,
    error: 'Terminal scope could not be stopped',
  };
  await mockWorkspace(page, [run]);
  await page.getByRole('button', { name: 'Terminal history' }).click();
  await page.getByRole('region', { name: 'History' }).getByRole('button', { name: /Cancelled build/ }).click();
  const cleanup = page.getByRole('button', { name: 'Retry cleanup', exact: true });
  await expect(cleanup).toBeVisible();
  await cleanup.click();
  await page.getByRole('dialog', { name: 'Retry cleanup' }).getByRole('button', { name: 'Retry cleanup' }).click();
  await expect(page.getByRole('dialog')).toBeHidden();
  await expect(cleanup).toBeHidden();
  expect(await page.evaluate(() => (window as WorkspaceWindow).workspaceMock.calls
    .filter(call => call.command === 'terminal_stop'))).toEqual([
    { command: 'terminal_stop', args: { id: 'cancelled-run' } },
  ]);
});

test('Focus controls an attributed timer across navigation and shows completed statistics', async ({ page }) => {
  await page.addInitScript(() => {
    let timer: { id: string; projectPath: string; remainingMs: number; paused: boolean } | null = null;
    let completed = false;
    const route = async (command: string, args: { minutes?: number; project?: string; id?: string; action?: string } = {}) => {
      switch (command) {
        case 'terminal_list': return [];
        case 'media_now_playing': return { kind: 'unavailable' };
        case 'project_list': return [{ id: '17', path: '/work/project', available: true }];
        case 'focus_status': return { timer, checkpointError: false };
        case 'focus_start':
          if (args.minutes !== 2 || args.project !== '17') throw new Error('Incorrect timer settings');
          timer = { id: '1', projectPath: '/work/project', remainingMs: 120_000, paused: false };
          return { timer, checkpointError: false };
        case 'focus_change':
          if (!timer || args.id !== timer.id) throw new Error('Incorrect timer ID');
          if (args.action === 'pause') timer = { ...timer, paused: true, remainingMs: 60_000 };
          else if (args.action === 'resume') timer = { ...timer, paused: false };
          else if (args.action === 'finish') {
            completed = true;
            timer = null;
          } else throw new Error('Incorrect action');
          return { timer, checkpointError: false };
        case 'focus_history': return completed
          ? [{ id: '1', projectPath: '/work/project', startedUtcMs: 1_710_045_000_000, status: 'completed', elapsedMs: 60_000 }]
          : [];
        case 'focus_statistics': return completed
          ? [{ period: 'week', today: false, projectPath: '/work/project', elapsedMs: 60_000, sessions: 1 }]
          : [];
        default: throw new Error('Unexpected command: ' + command);
      }
    };
    Object.assign(window, { isTauri: true, __TAURI_INTERNALS__: { invoke: route } });
  });
  await page.goto(appUrl);
  const navigation = page.getByRole('navigation', { name: 'Workspace' });
  const overview = navigation.getByRole('button', { name: 'Overview' });
  const focus = navigation.getByRole('button', { name: 'Focus' });
  await focus.click();
  await expect(page.getByRole('spinbutton', { name: 'Duration in minutes' })).toHaveValue('25');
  await page.getByRole('spinbutton', { name: 'Duration in minutes' }).fill('2');
  await page.getByRole('combobox', { name: 'Project' }).selectOption('17');
  await page.getByRole('button', { name: 'Start focus' }).click();
  await expect(page.getByRole('timer')).toHaveText('2:00');
  await page.getByRole('button', { name: 'Pause' }).click();
  await expect(page.getByRole('timer')).toHaveText('1:00');
  await overview.click();
  await expect(page.getByRole('region', { name: 'Focus state' })).toContainText('Paused · 1:00 remaining');
  await focus.click();
  await page.getByRole('button', { name: 'Resume' }).click();
  await expect(page.getByRole('button', { name: 'Pause' })).toBeVisible();
  await page.getByRole('button', { name: 'Finish' }).click();
  await expect(page.getByRole('region', { name: 'Focus history' })).toContainText('/work/project · 1 min · Completed');
  await expect(page.getByRole('region', { name: 'Completed focus statistics' })).toContainText('This week · /work/project · 1 min · 1 session');
});

test('TASK-021 keeps a long standalone run cancellable after 51 newer attempts settle', async ({ page }) => {
  await page.addInitScript(() => {
    const project = { id: '17', path: '/work/project', available: true };
    const settled = Array.from({ length: 51 }, (_, index) => ({
      id: String(52 - index), provider: 'codex', base: 'b'.repeat(40), state: 'succeeded',
    }));
    let history: typeof settled = [];
    let live = true;
    const route = async (command: string, args: { handle?: string } = {}) => {
      switch (command) {
        case 'terminal_list':
        case 'headless_tasks': return [];
        case 'media_now_playing': return { kind: 'unavailable' };
        case 'project_list': return [project];
        case 'headless_attempts': return live
          ? [...history.slice(0, 50), { id: '1', provider: 'codex', base: 'a'.repeat(40), state: 'running' }]
          : history.slice(0, 50);
        case 'headless_cancel':
          if (args.handle !== '1' || !live) throw new Error('Unexpected cancellation handle');
          live = false;
          return;
        default: throw new Error('Unexpected command: ' + command);
      }
    };
    Object.assign(window, {
      isTauri: true,
      __TAURI_INTERNALS__: { invoke: route },
      settleNewerAttempts: () => { history = settled; },
    });
  });

  await page.goto(appUrl);
  await page.getByRole('navigation', { name: 'Workspace' }).getByRole('button', { name: 'Projects' }).click();
  await page.getByRole('button', { name: 'Headless runs for /work/project' }).click();
  const history = page.getByRole('list', { name: 'Headless attempt history' });
  const live = history.getByRole('listitem').filter({ hasText: 'aaaaaaaaaaaa' });
  await expect(live).toContainText('Running');
  await page.evaluate(() => (window as unknown as { settleNewerAttempts: () => void }).settleNewerAttempts());
  await expect(history.getByText('Completed', { exact: true })).toHaveCount(50);
  await expect(live).toContainText('Running');
  await live.getByRole('button', { name: 'Cancel run' }).click();
  await expect(live).toHaveCount(0);
  await expect(history.getByText('Completed', { exact: true })).toHaveCount(50);
});

test('TASK-021 keeps cancellation and snapshot discard available when both workers are busy', async ({ page }) => {
  await page.addInitScript(() => {
    const project = { id: '17', path: '/work/project', available: true };
    const base = 'a'.repeat(40);
    const workers = [
      { id: '1', provider: 'codex', base, state: 'running' },
      { id: '2', provider: 'codex', base, state: 'running', taskId: '3' },
    ];
    const task = { id: '3', name: 'Running task', state: 'running', ready: false, dependencies: [] };
    let prepared: string | null = null;
    let queued: string | null = null;
    let release: (() => void) | undefined;
    let counter = 0;
    const route = async (command: string, args: { token?: string; handle?: string } = {}) => {
      switch (command) {
        case 'terminal_list': return [];
        case 'media_now_playing': return { kind: 'unavailable' };
        case 'project_list': return [project];
        case 'headless_tasks': return [task];
        case 'headless_attempts':
          return queued ? [{ id: queued, provider: 'codex', base, state: 'queued' }, ...workers] : workers;
        case 'headless_prepare':
          prepared = 'snapshot-' + ++counter;
          return { token: prepared, project: project.id, path: project.path, provider: 'codex', base, upstreams: [] };
        case 'headless_approve':
          if (!prepared || args.token !== prepared) throw new Error('Missing prepared snapshot');
          queued = prepared;
          prepared = null;
          await new Promise<void>(resolve => { release = resolve; });
          return args.token;
        case 'headless_cancel':
          if (args.handle === prepared) prepared = null;
          else if (args.handle === queued) queued = null;
          else throw new Error('Unexpected cancellation handle');
          return;
        default: throw new Error('Unexpected command: ' + command);
      }
    };
    Object.assign(window, {
      isTauri: true,
      __TAURI_INTERNALS__: { invoke: route },
      headlessFixture: { admitted: () => !!release, release: () => { release?.(); release = undefined; } },
    });
  });

  await page.goto(appUrl);
  await page.getByRole('navigation', { name: 'Workspace' }).getByRole('button', { name: 'Projects' }).click();
  await page.getByRole('button', { name: 'Headless runs for /work/project' }).click();
  const panel = page.getByRole('region', { name: 'Headless runs', exact: true });
  const prepare = panel.getByRole('button', { name: 'Prepare tracked snapshot' });
  const approve = panel.getByRole('button', { name: 'Approve and run' });
  const discard = panel.getByRole('button', { name: 'Discard snapshot' });
  const history = panel.getByRole('list', { name: 'Headless attempt history' });
  const queued = history.getByRole('listitem').filter({ hasText: 'Queued' });

  async function submit() {
    await prepare.click();
    await panel.getByRole('textbox', { name: 'Prompt' }).fill('Synthetic queued prompt');
    await approve.click();
    await expect.poll(() => page.evaluate(() =>
      (window as unknown as { headlessFixture: { admitted: () => boolean } }).headlessFixture.admitted()
    )).toBe(true);
  }

  const release = () => page.evaluate(() =>
    (window as unknown as { headlessFixture: { release: () => void } }).headlessFixture.release()
  );

  await submit();
  await expect(approve).toBeDisabled();
  await expect(discard).toBeEnabled();
  await expect(panel.getByRole('button', { name: 'Cancel task' })).toBeEnabled();
  await expect(history.getByRole('listitem').filter({ hasText: 'Running' })
    .getByRole('button', { name: 'Cancel run' })).toBeEnabled();
  await release();
  await expect(prepare).toBeEnabled();
  await expect(queued).toBeVisible();
  await queued.getByRole('button', { name: 'Cancel run' }).click();
  await expect(queued).toHaveCount(0);
  await expect(history.getByText('Running', { exact: true })).toHaveCount(2);

  await submit();
  await discard.click();
  await expect(discard).toHaveCount(0);
  await release();
  await expect(prepare).toBeEnabled();
  await expect(queued).toHaveCount(0);
  await expect(history.getByText('Running', { exact: true })).toHaveCount(2);
});

test('TASK-021 standalone approval keeps the prompt and snapshot after a locked SQLite insert', async ({ page }) => {
  await page.addInitScript(() => {
    const project = { id: '17', path: '/work/project', available: true };
    const base = 'a'.repeat(40);
    let inserted = false;
    let rejectInsert = true;
    const route = async (command: string, args: { token?: string; prompt?: string } = {}) => {
      switch (command) {
        case 'terminal_list':
        case 'headless_tasks': return [];
        case 'media_now_playing': return { kind: 'unavailable' };
        case 'project_list': return [project];
        case 'headless_attempts':
          return inserted ? [{ id: '1', provider: 'codex', base, state: 'queued' }] : [];
        case 'headless_prepare':
          return { token: 'fixture-snapshot', project: project.id, path: project.path, provider: 'codex', base, upstreams: [] };
        case 'headless_approve':
          if (args.token !== 'fixture-snapshot' || args.prompt !== 'Keep this prompt') throw new Error('Approval changed');
          if (rejectInsert) {
            rejectInsert = false;
            throw new Error('Record queued headless attempt: database is locked');
          }
          inserted = true;
          return '1';
        default: throw new Error('Unexpected command: ' + command);
      }
    };
    Object.assign(window, { isTauri: true, __TAURI_INTERNALS__: { invoke: route } });
  });

  await page.goto(appUrl);
  await page.getByRole('navigation', { name: 'Workspace' }).getByRole('button', { name: 'Projects' }).click();
  await page.getByRole('button', { name: 'Headless runs for /work/project' }).click();
  const panel = page.getByRole('region', { name: 'Headless runs', exact: true });
  const prompt = panel.getByRole('textbox', { name: 'Prompt' });
  const approve = panel.getByRole('button', { name: 'Approve and run' });
  const history = panel.getByRole('list', { name: 'Headless attempt history' });
  await panel.getByRole('button', { name: 'Prepare tracked snapshot' }).click();
  await prompt.fill('Keep this prompt');
  await approve.click();

  await expect(panel.getByRole('alert')).toContainText('database is locked');
  await expect(prompt).toHaveValue('Keep this prompt');
  await expect(panel.getByRole('button', { name: 'Discard snapshot' })).toBeEnabled();
  await expect(history.getByText('Queued', { exact: true })).toHaveCount(0);

  await approve.click();
  await expect(prompt).toHaveCount(0);
  await expect(history.getByText('Queued', { exact: true })).toBeVisible();
});

test('TASK-021 protects a scheduled snapshot during submission and keeps it after discard fails', async ({ page }) => {
  await page.addInitScript(() => {
    const project = { id: '17', path: '/work/project', available: true };
    const task = { id: '3', name: 'Ready task', state: 'pending', ready: true, dependencies: [] };
    let rejectSubmission: (() => void) | undefined;
    let rejectDiscard = true;
    const route = async (command: string, args: { handle?: string } = {}) => {
      switch (command) {
        case 'terminal_list':
        case 'headless_attempts': return [];
        case 'media_now_playing': return { kind: 'unavailable' };
        case 'project_list': return [project];
        case 'headless_tasks': return [task];
        case 'headless_prepare':
          return { token: 'scheduled-snapshot', project: project.id, path: project.path,
            provider: 'codex', base: 'a'.repeat(40), upstreams: [], task: task.id };
        case 'headless_approve':
          return new Promise((_, reject) => {
            rejectSubmission = () => reject(new Error('Queue write failed'));
          });
        case 'headless_cancel':
          if (args.handle !== 'scheduled-snapshot') throw new Error('Unexpected cancellation handle');
          if (rejectDiscard) {
            rejectDiscard = false;
            throw new Error('Discard failed');
          }
          return;
        default: throw new Error('Unexpected command: ' + command);
      }
    };
    Object.assign(window, {
      isTauri: true,
      __TAURI_INTERNALS__: { invoke: route },
      rejectSubmission: () => rejectSubmission?.(),
    });
  });

  await page.goto(appUrl);
  await page.getByRole('navigation', { name: 'Workspace' }).getByRole('button', { name: 'Projects' }).click();
  await page.getByRole('button', { name: 'Headless runs for /work/project' }).click();
  const panel = page.getByRole('region', { name: 'Headless runs', exact: true });
  const prompt = panel.getByRole('textbox', { name: 'Prompt' });
  const discard = panel.getByRole('button', { name: 'Discard snapshot' });
  await panel.getByRole('button', { name: 'Prepare task snapshot' }).click();
  await prompt.fill('Keep this scheduled prompt');
  await panel.getByRole('button', { name: 'Approve and queue' }).click();
  await expect(discard).toBeDisabled();
  await page.evaluate(() => (window as unknown as { rejectSubmission: () => void }).rejectSubmission());
  await expect(panel.getByRole('alert')).toHaveText('Queue write failed');
  await discard.click();
  await expect(panel.getByRole('alert')).toHaveText('Discard failed');
  await expect(prompt).toHaveValue('Keep this scheduled prompt');
  await discard.click();
  await expect(prompt).toHaveCount(0);
});

test('TASK-021 clears an expired standalone snapshot when discard reports it is gone', async ({ page }) => {
  await page.addInitScript(() => {
    const project = { id: '17', path: '/work/project', available: true };
    const route = async (command: string) => {
      switch (command) {
        case 'terminal_list':
        case 'headless_attempts':
        case 'headless_tasks': return [];
        case 'media_now_playing': return { kind: 'unavailable' };
        case 'project_list': return [project];
        case 'headless_prepare':
          return { token: 'expired-snapshot', project: project.id, path: project.path,
            provider: 'codex', base: 'a'.repeat(40), upstreams: [] };
        case 'headless_cancel': throw new Error('Headless attempt is no longer active');
        default: throw new Error('Unexpected command: ' + command);
      }
    };
    Object.assign(window, { isTauri: true, __TAURI_INTERNALS__: { invoke: route } });
  });

  await page.goto(appUrl);
  await page.getByRole('navigation', { name: 'Workspace' }).getByRole('button', { name: 'Projects' }).click();
  await page.getByRole('button', { name: 'Headless runs for /work/project' }).click();
  const panel = page.getByRole('region', { name: 'Headless runs', exact: true });
  const prepare = panel.getByRole('button', { name: 'Prepare tracked snapshot' });
  await prepare.click();
  await panel.getByRole('textbox', { name: 'Prompt' }).fill('Expired before approval');
  await panel.getByRole('button', { name: 'Discard snapshot' }).click();
  await expect(panel.getByRole('textbox', { name: 'Prompt' })).toHaveCount(0);
  await expect(prepare).toBeEnabled();
  await prepare.click();
  await expect(panel.getByRole('textbox', { name: 'Prompt' })).toBeVisible();
});

test('TASK-022 shows a produced diff read-only and applies exactly the shown digest', async ({ page }) => {
  await page.addInitScript(() => {
    const project = { id: '17', path: '/work/project', available: true };
    const digest = 'd'.repeat(64);
    const diff = 'diff --git a/tracked b/tracked\n--- a/tracked\n+++ b/tracked\n@@ -1 +1 @@\n-committed\n+changed\n';
    let state = 'ready';
    const applied: unknown[] = [];
    const route = async (command: string, args: { attempt?: string; digest?: string } = {}) => {
      switch (command) {
        case 'terminal_list': return [];
        case 'media_now_playing': return { kind: 'unavailable' };
        case 'project_list': return [project];
        case 'headless_tasks': return [];
        case 'headless_attempts': return [{ id: '5', provider: 'codex', base: 'a'.repeat(40), state: 'succeeded' }];
        case 'headless_patch': return { attempt: '5', base: 'a'.repeat(40), digest, state, reason: '', patch: diff };
        case 'headless_patch_apply':
          applied.push(args);
          state = 'applied';
          return;
        default: throw new Error('Unexpected command: ' + command);
      }
    };
    Object.assign(window, { isTauri: true, __TAURI_INTERNALS__: { invoke: route }, appliedCalls: applied });
  });

  await page.goto(appUrl);
  await page.getByRole('navigation', { name: 'Workspace' }).getByRole('button', { name: 'Projects' }).click();
  await page.getByRole('button', { name: 'Headless runs for /work/project' }).click();
  const panel = page.getByRole('region', { name: 'Headless runs', exact: true });
  await panel.getByRole('button', { name: 'Review diff' }).click();
  const diff = panel.getByRole('region', { name: 'Reviewed diff for attempt 5' });
  await expect(diff.getByLabel('Reviewed diff')).toContainText('+changed');
  await diff.getByRole('button', { name: 'Apply reviewed diff' }).click();
  await expect(diff.getByRole('status').first()).toHaveText(/Applied to the working tree/);
  const calls = await page.evaluate(() => (window as unknown as { appliedCalls: unknown[] }).appliedCalls);
  expect(calls).toEqual([{ project: '17', attempt: '5', digest: 'd'.repeat(64) }]);
});

test('TASK-022 shows a conflict and keeps the patch ready to apply', async ({ page }) => {
  await page.addInitScript(() => {
    const project = { id: '17', path: '/work/project', available: true };
    const route = async (command: string) => {
      switch (command) {
        case 'terminal_list': return [];
        case 'media_now_playing': return { kind: 'unavailable' };
        case 'project_list': return [project];
        case 'headless_tasks': return [];
        case 'headless_attempts': return [{ id: '5', provider: 'codex', base: 'a'.repeat(40), state: 'succeeded' }];
        case 'headless_patch': return { attempt: '5', base: 'a'.repeat(40), digest: 'e'.repeat(64), state: 'ready', reason: '', patch: 'diff --git a/x b/x\n' };
        case 'headless_patch_apply':
          throw new Error('The patch conflicts with the working tree. Nothing was applied and the patch is retained.');
        default: throw new Error('Unexpected command: ' + command);
      }
    };
    Object.assign(window, { isTauri: true, __TAURI_INTERNALS__: { invoke: route } });
  });

  await page.goto(appUrl);
  await page.getByRole('navigation', { name: 'Workspace' }).getByRole('button', { name: 'Projects' }).click();
  await page.getByRole('button', { name: 'Headless runs for /work/project' }).click();
  const panel = page.getByRole('region', { name: 'Headless runs', exact: true });
  await panel.getByRole('button', { name: 'Review diff' }).click();
  await panel.getByRole('button', { name: 'Apply reviewed diff' }).click();
  await expect(panel.getByRole('alert')).toHaveText(/The patch conflicts with the working tree/);
  await expect(panel.getByRole('button', { name: 'Apply reviewed diff' })).toBeEnabled();
});

test('TASK-022 refuses to apply onto a dirty tree and reports the refusal', async ({ page }) => {
  await page.addInitScript(() => {
    const project = { id: '17', path: '/work/project', available: true };
    const route = async (command: string) => {
      switch (command) {
        case 'terminal_list': return [];
        case 'media_now_playing': return { kind: 'unavailable' };
        case 'project_list': return [project];
        case 'headless_tasks': return [];
        case 'headless_attempts': return [{ id: '6', provider: 'codex', base: 'b'.repeat(40), state: 'succeeded' }];
        case 'headless_patch': return { attempt: '6', base: 'b'.repeat(40), digest: 'f'.repeat(64), state: 'ready', reason: '', patch: 'diff --git a/x b/x\n' };
        case 'headless_patch_apply':
          throw new Error('The project has uncommitted or untracked changes. Nothing was applied.');
        default: throw new Error('Unexpected command: ' + command);
      }
    };
    Object.assign(window, { isTauri: true, __TAURI_INTERNALS__: { invoke: route } });
  });

  await page.goto(appUrl);
  await page.getByRole('navigation', { name: 'Workspace' }).getByRole('button', { name: 'Projects' }).click();
  await page.getByRole('button', { name: 'Headless runs for /work/project' }).click();
  const panel = page.getByRole('region', { name: 'Headless runs', exact: true });
  await panel.getByRole('button', { name: 'Review diff' }).click();
  await panel.getByRole('button', { name: 'Apply reviewed diff' }).click();
  await expect(panel.getByRole('alert')).toHaveText('The project has uncommitted or untracked changes. Nothing was applied.');
});

test('TASK-022 shows an interrupted apply with the reason its restore was not verified', async ({ page }) => {
  await page.addInitScript(() => {
    const project = { id: '17', path: '/work/project', available: true };
    const route = async (command: string) => {
      switch (command) {
        case 'terminal_list': return [];
        case 'media_now_playing': return { kind: 'unavailable' };
        case 'project_list': return [project];
        case 'headless_tasks': return [];
        case 'headless_attempts': return [{ id: '7', provider: 'codex', base: 'c'.repeat(40), state: 'succeeded' }];
        case 'headless_patch': return {
          attempt: '7', base: 'c'.repeat(40), digest: '0'.repeat(64), state: 'interrupted',
          reason: 'Apply failed and the working tree could not be verified as restored. Inspect it before retrying.',
          patch: '',
        };
        default: throw new Error('Unexpected command: ' + command);
      }
    };
    Object.assign(window, { isTauri: true, __TAURI_INTERNALS__: { invoke: route } });
  });

  await page.goto(appUrl);
  await page.getByRole('navigation', { name: 'Workspace' }).getByRole('button', { name: 'Projects' }).click();
  await page.getByRole('button', { name: 'Headless runs for /work/project' }).click();
  const panel = page.getByRole('region', { name: 'Headless runs', exact: true });
  await panel.getByRole('button', { name: 'Review diff' }).click();
  const review = panel.getByRole('region', { name: 'Reviewed diff for attempt 7' });
  await expect(review.getByRole('status').first()).toHaveText(/Interrupted while applying/);
  await expect(review).toContainText('could not be verified as restored');
  await expect(review.getByRole('button', { name: 'Apply reviewed diff' })).toHaveCount(0);
});
