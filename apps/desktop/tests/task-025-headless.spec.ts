import { expect, test as base, type Page } from '@playwright/test';
import { build } from 'vite';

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

// Each call is one backend outcome, consumed in order: { error } rejects, { hold: true } waits
// until the test calls window.headlessRelease(), and {} succeeds.
interface Step { error?: string; hold?: boolean }
interface Mock { scheduled: boolean; approve: Step[]; cancel: Step[] }

async function install(page: Page, mock: Mock) {
  await page.addInitScript((config: Mock) => {
    const project = { id: '17', path: '/work/project', available: true };
    const base = 'a'.repeat(40);
    const task = { id: '3', name: 'Ready task', state: 'pending', ready: true, dependencies: [] };
    const steps: Record<'approve' | 'cancel', Step[]> = { approve: [...config.approve], cancel: [...config.cancel] };
    let release: (() => void) | undefined;
    let admitted = false;
    let counter = 0;
    const outcome = async (step: Step | undefined) => {
      if (step?.hold) await new Promise<void>(resolve => { release = resolve; });
      if (step?.error) throw new Error(step.error);
    };
    const route = async (command: string) => {
      switch (command) {
        case 'terminal_list': return [];
        case 'media_now_playing': return { kind: 'unavailable' };
        case 'project_list': return [project];
        case 'headless_tasks': return config.scheduled ? [task] : [];
        case 'headless_attempts': return admitted ? [{ id: '1', provider: 'codex', base, state: 'queued' }] : [];
        case 'headless_prepare':
          return { token: 'snapshot-' + ++counter, project: project.id, path: project.path, provider: 'codex', base,
            upstreams: [], ...(config.scheduled ? { task: task.id } : {}) };
        case 'headless_approve':
          await outcome(steps.approve.shift());
          admitted = true;
          return '1';
        case 'headless_cancel':
          await outcome(steps.cancel.shift());
          return;
        default: throw new Error('Unexpected command: ' + command);
      }
    };
    Object.assign(window, {
      isTauri: true,
      __TAURI_INTERNALS__: { invoke: route },
      headlessRelease: () => { release?.(); release = undefined; },
    });
  }, mock);
  await page.goto(appUrl);
  await page.getByRole('navigation', { name: 'Workspace' }).getByRole('button', { name: 'Projects' }).click();
  await page.getByRole('button', { name: 'Headless runs for /work/project' }).click();
  return page.getByRole('region', { name: 'Headless runs', exact: true });
}

const release = (page: Page) => page.evaluate(() => (window as unknown as { headlessRelease: () => void }).headlessRelease());

test('TASK-025 prepared enters submitting and freezes the approve control while the call is held', async ({ page }) => {
  const panel = await install(page, { scheduled: false, approve: [{ hold: true }], cancel: [] });
  await panel.getByRole('button', { name: 'Prepare tracked snapshot' }).click();
  await expect(panel).toHaveAttribute('data-approval-phase', 'prepared');
  await panel.getByRole('textbox', { name: 'Prompt' }).fill('Synthetic prompt');
  await panel.getByRole('button', { name: 'Approve and run' }).click();
  await expect(panel).toHaveAttribute('data-approval-phase', 'submitting');
  await expect(panel.getByRole('button', { name: 'Approve and run' })).toBeDisabled();
  await expect(panel.getByRole('textbox', { name: 'Prompt' })).toHaveAttribute('readonly', '');
  await expect(panel.getByRole('button', { name: 'Discard snapshot' })).toBeEnabled();
  await release(page);
});

test('TASK-025 submitting enters admitted on success and clears the form', async ({ page }) => {
  const panel = await install(page, { scheduled: false, approve: [{}], cancel: [] });
  await panel.getByRole('button', { name: 'Prepare tracked snapshot' }).click();
  await panel.getByRole('textbox', { name: 'Prompt' }).fill('Synthetic prompt');
  await panel.getByRole('button', { name: 'Approve and run' }).click();
  await expect(panel).toHaveAttribute('data-approval-phase', 'admitted');
  await expect(panel.getByRole('textbox', { name: 'Prompt' })).toHaveCount(0);
  await expect(panel.getByRole('list', { name: 'Headless attempt history' }).getByText('Queued', { exact: true })).toBeVisible();
});

test('TASK-025 submitting enters failed on a generic rejection and keeps the prompt for retry', async ({ page }) => {
  const panel = await install(page, { scheduled: false, approve: [{ error: 'Record queued headless attempt: database is locked' }, {}], cancel: [] });
  const prompt = panel.getByRole('textbox', { name: 'Prompt' });
  await panel.getByRole('button', { name: 'Prepare tracked snapshot' }).click();
  await prompt.fill('Keep this prompt');
  await panel.getByRole('button', { name: 'Approve and run' }).click();
  await expect(panel).toHaveAttribute('data-approval-phase', 'failed');
  await expect(panel.getByRole('alert')).toHaveText('Record queued headless attempt: database is locked');
  await expect(prompt).toHaveValue('Keep this prompt');
  await expect(panel.getByRole('button', { name: 'Approve and run' })).toBeEnabled();
  await panel.getByRole('button', { name: 'Approve and run' }).click();
  await expect(panel).toHaveAttribute('data-approval-phase', 'admitted');
  await expect(prompt).toHaveCount(0);
});

test('TASK-025 submitting enters expired on an expired snapshot, clears it and shows a plain notice', async ({ page }) => {
  const panel = await install(page, { scheduled: false, approve: [{ error: 'Headless snapshot approval is invalid or expired' }], cancel: [] });
  await panel.getByRole('button', { name: 'Prepare tracked snapshot' }).click();
  await panel.getByRole('textbox', { name: 'Prompt' }).fill('Expired prompt');
  await panel.getByRole('button', { name: 'Approve and run' }).click();
  await expect(panel).toHaveAttribute('data-approval-phase', 'expired');
  await expect(panel.getByRole('textbox', { name: 'Prompt' })).toHaveCount(0);
  await expect(panel.getByRole('alert')).toHaveText('This snapshot has expired. Prepare a new one.');
  await expect(panel.getByRole('button', { name: 'Prepare tracked snapshot' })).toBeEnabled();
});

test('TASK-025 prepared enters none when a standalone discard succeeds', async ({ page }) => {
  const panel = await install(page, { scheduled: false, approve: [], cancel: [{}] });
  await panel.getByRole('button', { name: 'Prepare tracked snapshot' }).click();
  await panel.getByRole('textbox', { name: 'Prompt' }).fill('Discard me');
  await panel.getByRole('button', { name: 'Discard snapshot' }).click();
  await expect(panel).toHaveAttribute('data-approval-phase', 'none');
  await expect(panel.getByRole('textbox', { name: 'Prompt' })).toHaveCount(0);
  await expect(panel.getByRole('button', { name: 'Prepare tracked snapshot' })).toBeEnabled();
});

test('TASK-025 standalone discard leaves the form to none even when the discard call fails', async ({ page }) => {
  const panel = await install(page, { scheduled: false, approve: [], cancel: [{ error: 'Discard failed' }] });
  await panel.getByRole('button', { name: 'Prepare tracked snapshot' }).click();
  await panel.getByRole('button', { name: 'Discard snapshot' }).click();
  await expect(panel).toHaveAttribute('data-approval-phase', 'none');
  await expect(panel.getByRole('alert')).toHaveText('Discard failed');
  await expect(panel.getByRole('textbox', { name: 'Prompt' })).toHaveCount(0);
});

test('TASK-025 discarding an admitted scheduled snapshot reports it is in History, not expired', async ({ page }) => {
  const panel = await install(page, { scheduled: true, approve: [], cancel: [{ error: 'Headless attempt is no longer active' }] });
  await panel.getByRole('button', { name: 'Prepare task snapshot' }).click();
  await panel.getByRole('textbox', { name: 'Prompt' }).fill('Gone prompt');
  await panel.getByRole('button', { name: 'Discard snapshot' }).click();
  await expect(panel).toHaveAttribute('data-approval-phase', 'admitted');
  await expect(panel.getByRole('textbox', { name: 'Prompt' })).toHaveCount(0);
  await expect(panel.getByRole('alert')).toHaveText('This run was already admitted. Cancel it from History.');
  await expect(panel.getByRole('alert')).not.toContainText('expired');
});

test('TASK-025 submitting disables scheduled discard until admission settles', async ({ page }) => {
  const panel = await install(page, { scheduled: true, approve: [{ hold: true }], cancel: [] });
  await panel.getByRole('button', { name: 'Prepare task snapshot' }).click();
  await panel.getByRole('textbox', { name: 'Prompt' }).fill('Scheduled prompt');
  await panel.getByRole('button', { name: 'Approve and queue' }).click();
  await expect(panel).toHaveAttribute('data-approval-phase', 'submitting');
  await expect(panel.getByRole('button', { name: 'Discard snapshot' })).toBeDisabled();
  await release(page);
  await expect(panel).toHaveAttribute('data-approval-phase', 'admitted');
});

test('TASK-025 failed keeps a scheduled snapshot after a generic discard failure and clears on retry', async ({ page }) => {
  const panel = await install(page, { scheduled: true, approve: [], cancel: [{ error: 'Discard failed' }, {}] });
  const prompt = panel.getByRole('textbox', { name: 'Prompt' });
  await panel.getByRole('button', { name: 'Prepare task snapshot' }).click();
  await prompt.fill('Keep this scheduled prompt');
  await panel.getByRole('button', { name: 'Discard snapshot' }).click();
  await expect(panel).toHaveAttribute('data-approval-phase', 'failed');
  await expect(panel.getByRole('alert')).toHaveText('Discard failed');
  await expect(prompt).toHaveValue('Keep this scheduled prompt');
  await panel.getByRole('button', { name: 'Discard snapshot' }).click();
  await expect(panel).toHaveAttribute('data-approval-phase', 'none');
  await expect(prompt).toHaveCount(0);
});

test('TASK-025 a late approve reply after discard and a new prepare does not touch the new snapshot', async ({ page }) => {
  const panel = await install(page, { scheduled: false, approve: [{ hold: true }], cancel: [{}] });
  await panel.getByRole('button', { name: 'Prepare tracked snapshot' }).click();
  await expect(panel).toHaveAttribute('data-approval-phase', 'prepared');
  await panel.getByRole('textbox', { name: 'Prompt' }).fill('First prompt');
  await panel.getByRole('button', { name: 'Approve and run' }).click();
  await expect(panel).toHaveAttribute('data-approval-phase', 'submitting');
  await panel.getByRole('button', { name: 'Discard snapshot' }).click();
  await expect(panel).toHaveAttribute('data-approval-phase', 'none');
  await panel.getByRole('button', { name: 'Prepare tracked snapshot' }).click();
  await expect(panel).toHaveAttribute('data-approval-phase', 'prepared');
  await panel.getByRole('textbox', { name: 'Prompt' }).fill('Second prompt');
  await release(page);
  await page.evaluate(() => new Promise(resolve => setTimeout(resolve, 100)));
  await expect(panel).toHaveAttribute('data-approval-phase', 'prepared');
  await expect(panel.getByRole('textbox', { name: 'Prompt' })).toHaveValue('Second prompt');
  await expect(panel.getByRole('alert')).toHaveCount(0);
});
