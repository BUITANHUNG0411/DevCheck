import { expect, test as base, type Page } from '@playwright/test';
import { build } from 'vite';
import type { NowPlaying } from '../src/terminal-api';

type MediaMock = NowPlaying | { error: string };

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
  await page.route('**/*', async route => {
    const url = new URL(route.request().url());
    const asset = assets.get(url.pathname === '/' ? '/index.html' : url.pathname);
    if (url.origin === new URL(appUrl).origin && asset) await route.fulfill(asset);
    else await route.abort();
  });
});

async function installMediaMock(page: Page) {
  await page.addInitScript(() => {
    const state: { current: MediaMock | null } = { current: null };
    const readReply = (): MediaMock | null => state.current;
    let releaseFirst: (() => void) | null = null;
    const firstMedia = new Promise<void>(resolve => { releaseFirst = resolve; });
    window.addEventListener('devdeck-test-media', event => {
      state.current = (event as CustomEvent<MediaMock>).detail;
      if (releaseFirst) {
        releaseFirst();
        releaseFirst = null;
      }
    });
    Object.assign(window, {
      isTauri: true,
      __TAURI_INTERNALS__: {
        invoke: async (command: string) => {
          if (command === 'terminal_list') return [];
          if (command !== 'media_now_playing') throw new Error('Unexpected command: ' + command);
          if (readReply() === null) await firstMedia;
          const reply = readReply();
          if (reply === null) throw new Error('Missing mocked media response');
          if ('error' in reply) throw new Error(reply.error);
          return reply;
        },
      },
    });
  });
}

const setMedia = (page: Page, next: MediaMock) =>
  page.evaluate((detail: MediaMock) =>
    window.dispatchEvent(new CustomEvent('devdeck-test-media', { detail })), next);

test('now playing progresses from loading to track metadata, fallbacks, and empty state', async ({ page }) => {
  await installMediaMock(page);
  await page.goto(appUrl);
  const card = page.getByRole('region', { name: 'Now playing' });
  const status = card.getByRole('status');
  await expect(status).toHaveText(/Loading playback state/);

  await setMedia(page, {
    kind: 'ready',
    track: { player: 'spotify', title: 'Track One', artist: 'Artist A', state: 'playing' },
  });
  await expect(status).toContainText('Track One');
  await expect(status).toContainText('Artist A · spotify · playing');

  await setMedia(page, {
    kind: 'ready',
    track: { player: '', title: '', artist: '', state: 'paused' },
  });
  await expect(status).toContainText('Untitled', { timeout: 6000 });
  await expect(status).toContainText('Unknown artist · Unknown player · paused');

  await setMedia(page, { kind: 'ready', track: null });
  await expect(status).toHaveText(/No active player/, { timeout: 6000 });
});

test('now playing handles unavailable bus, IPC error, and recovery', async ({ page }) => {
  await installMediaMock(page);
  await page.goto(appUrl);
  const card = page.getByRole('region', { name: 'Now playing' });
  const status = card.getByRole('status');

  await setMedia(page, { kind: 'unavailable' });
  await expect(status.getByText('Unavailable', { exact: true })).toBeVisible();
  await expect(status).toContainText('Requires a desktop media connection.');

  await setMedia(page, { error: 'MPRIS bridge offline' });
  await expect(status).toHaveText(/Error.*MPRIS bridge offline/, { timeout: 6000 });

  await setMedia(page, {
    kind: 'ready',
    track: { player: 'firefox.instance_1_105', title: 'Recovered Song', artist: 'Band', state: 'stopped' },
  });
  await expect(status).toContainText('Recovered Song', { timeout: 6000 });
  await expect(status).toContainText('Band · firefox.instance_1_105 · stopped');

  const navigation = page.getByRole('navigation', { name: 'Workspace' });
  await navigation.getByRole('button', { name: 'Settings' }).click();
  await setMedia(page, {
    kind: 'ready',
    track: { player: 'vlc', title: 'Next Track', artist: 'Solo', state: 'playing' },
  });
  await navigation.getByRole('button', { name: 'Overview' }).click();
  await expect(page.getByRole('region', { name: 'Now playing' }).getByRole('status')).toContainText('Next Track', { timeout: 6000 });
});

test('now playing wraps long metadata and escapes HTML-like text in narrow viewports', async ({ page }) => {
  await installMediaMock(page);
  await page.setViewportSize({ width: 360, height: 740 });
  await page.goto(appUrl);
  const card = page.getByRole('region', { name: 'Now playing' });
  const status = card.getByRole('status');

  const hostileTitle = '<img src=x onerror=alert(1)> ' + 'W'.repeat(170);
  await setMedia(page, {
    kind: 'ready',
    track: { player: 'custom-player', title: hostileTitle, artist: 'A'.repeat(200), state: 'playing' },
  });
  await expect(status).toContainText('<img src=x onerror=alert(1)>');
  await expect(card.locator('img')).toHaveCount(0);
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBe(360);
});
