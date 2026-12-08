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
